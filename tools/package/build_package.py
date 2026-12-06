"""Monta o pacote versionado e o manifesto com SHA-256 por arquivo (ADR 0029, ADR 0015).

  python3 tools/package/build_package.py stage --source PASTA --out PASTA_NOVA --component NOME ...
  python3 tools/package/build_package.py build --source PASTA --version V --out PASTA_SAIDA
      [--commit SHA --created-at INSTANTE]
  python3 tools/package/build_package.py verify --manifest ARQUIVO --archive ARQUIVO
  python3 tools/package/build_package.py verify-dir --manifest ARQUIVO --dir PASTA
  python3 tools/package/build_package.py inventory --manifest ARQUIVO [--component NOME ...]

`stage` copia para uma pasta nova só os executáveis Windows não vazios pedidos por `--component`, um nome sem `.exe`
por opção. `build` grava `ads-<versão>.zip` e `ads-<versão>.manifest.json` na pasta de saída (que tem de estar vazia ou não
existir e ficar fora da pasta de origem). O zip é determinístico: mesma entrada, mesmos bytes. `verify` reabre o zip e
falha se o arquivo, uma entrada, um tamanho ou um hash divergir do manifesto. Quem assina o manifesto é o workflow `release-draft.yml`.
Com `--commit` (40 hexadecimais minúsculos) e `--created-at` (instante UTC do contrato), sempre os dois juntos, grava
também `ads-<versão>.update.json` (`urn:ads:record:update-manifest:1`), o manifesto que o lançador lê (por padrão, ao lado
da pasta `ads-<versão>` onde o zip foi extraído), e recusa antes
de gravar qualquer coisa os caminhos fora de `urn:ads:common:relpath:1`, os que o lançador recusa
(`crates/launcher/src/verify.rs`) e os que só diferem em maiúsculas.
`verify-dir` faz a mesma conferência numa pasta já extraída, antes de qualquer passo de instalação: recusa arquivo
faltando, sobrando, de tamanho ou hash diferente, link simbólico e caminho que escape da pasta. Mantenha o manifesto
fora da pasta. `inventory` confere que o manifesto lista, na raiz do pacote, o lançador, o daemon, o host e a casca do Windows (nomes
de `defaults/launcher.toml`; `--component` troca a lista).
Erro de entrada ou de conferência termina com código 1.
"""

import argparse
import datetime
import hashlib
import json
import os
import re
import shutil
import stat
import sys
import zipfile
from pathlib import Path, PurePosixPath

SCHEMA = "urn:ads:manifest:package:1"
_PRERELEASE_ID = r"(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
SEMVER = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(-" + _PRERELEASE_ID + r"(\." + _PRERELEASE_ID + r")*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?"
)
WINDOWS_COMPONENTS = ("ads-launcher", "ads-daemon", "ads-ptyhost", "ads-shell")
EXE_SUFFIX = ".exe"
FIXED_TIME =(1980, 1, 1, 0, 0, 0)
CHUNK = 1 << 20
COMMIT = re.compile(r"[0-9a-f]{40}")
TIMESTAMP = re.compile(r"([0-9]{4})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.[0-9]{1,6})?Z")
RELPATH = re.compile(r"[A-Za-z0-9._-][A-Za-z0-9._/-]*")
RELPATH_MAX = 260
DEVICE_NAME = re.compile(r"con|prn|aux|nul|(?:com|lpt)[0-9]")


class PackageError(Exception):
    pass


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(CHUNK), b""):
            digest.update(chunk)
    return digest.hexdigest()


def check_version(version):
    if not isinstance(version, str) or not SEMVER.fullmatch(version):
        raise PackageError("versão inválida: %r" % (version,))


def check_entry_path(name):
    if not isinstance(name, str) or not name or "\\" in name or "\x00" in name:
        raise PackageError("caminho inválido no pacote: %r" % (name,))
    if PurePosixPath(name).is_absolute() or re.match(r"^[A-Za-z]:", name):
        raise PackageError("caminho inválido no pacote: %r" % (name,))
    if any(part in ("", ".", "..") for part in name.split("/")):
        raise PackageError("caminho inválido no pacote: %r" % (name,))


def update_header(commit, created_at):
    """Campos do manifesto de atualização que não dependem dos arquivos."""
    if commit is None or created_at is None:
        raise PackageError("--commit e --created-at só valem juntos")
    if not COMMIT.fullmatch(commit):
        raise PackageError("commit inválido (40 hexadecimais minúsculos): %r" % (commit,))
    match = TIMESTAMP.fullmatch(created_at)
    try:
        if not match:
            raise ValueError
        year, month, day, hour, minute, second = map(int, match.groups())
        # O calendário se repete a cada 400 anos; `date` não aceita o ano 0000, que o contrato aceita.
        datetime.date(2000 + year % 400, month, day)
        leap_second = (hour, minute, second) == (23, 59, 60)
        if not leap_second and (hour > 23 or minute > 59 or second > 59):
            raise ValueError
    except ValueError:
        raise PackageError("instante inválido (RFC 3339 em UTC, com Z): %r" % (created_at,)) from None
    day = created_at[:10].replace("-", "")
    return {"version": 1, "build": "dev-%s-%s" % (day, commit[:12]), "commit": commit, "created_at": created_at}


def launcher_refuses(segment):
    """Mesma regra de `safe_relative_path`; o que RELPATH já recusa não se repete aqui."""
    stem = segment.split(".")[0].lower()
    return not segment or segment.endswith(".") or DEVICE_NAME.fullmatch(stem) is not None


def check_update_path(name):
    if len(name) > RELPATH_MAX or not RELPATH.fullmatch(name) or any(map(launcher_refuses, name.split("/"))):
        raise PackageError("caminho que o manifesto de atualização não aceita: %r" % (name,))


def write_json(path, document):
    path.write_text(json.dumps(document, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n")


def collect(source):
    """Lista (caminho relativo, caminho real) em ordem estável; recusa link simbólico e arquivo especial."""
    source = Path(source)
    if not source.is_dir() or source.is_symlink():
        raise PackageError("a origem não é uma pasta: %s" % source)
    found = []
    stack = [source]
    while stack:
        folder = stack.pop()
        for child in folder.iterdir():
            mode = child.lstat().st_mode
            if stat.S_ISLNK(mode):
                raise PackageError("link simbólico não entra no pacote: %s" % child)
            if stat.S_ISDIR(mode):
                stack.append(child)
            elif stat.S_ISREG(mode):
                found.append((child.relative_to(source).as_posix(), child))
            else:
                raise PackageError("arquivo especial não entra no pacote: %s" % child)
    found.sort(key=lambda item: item[0])
    if not found:
        raise PackageError("a origem não tem arquivos")
    for name, _ in found:
        check_entry_path(name)
    return found


def build(source, version, out, commit=None, created_at=None):
    check_version(version)
    update = None if commit is None and created_at is None else update_header(commit, created_at)
    if Path(source).is_symlink():
        raise PackageError("a origem não pode ser um link simbólico: %s" % source)
    source = Path(source).resolve()
    out = Path(out).resolve()
    if out == source or source in out.parents or out in source.parents:
        raise PackageError("a saída tem de ficar fora da origem, e a origem fora da saída")
    if out.exists() and (not out.is_dir() or any(out.iterdir())):
        raise PackageError("a pasta de saída tem de estar vazia ou não existir: %s" % out)
    files = collect(source)
    if update:
        listed = set()
        for name, _ in files:
            check_update_path(name)
            if name.lower() in listed:
                raise PackageError("caminho repetido sem diferenciar maiúsculas: %r" % (name,))
            listed.add(name.lower())
    out.mkdir(parents=True, exist_ok=True)
    archive_path = out / ("ads-%s.zip" % version)
    entries = []
    with zipfile.ZipFile(archive_path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for name, real in files:
            info = zipfile.ZipInfo(name, FIXED_TIME)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            info.create_system = 3
            digest = hashlib.sha256()
            size = 0
            with open(real, "rb") as handle, archive.open(info, "w", force_zip64=True) as target:
                for chunk in iter(lambda: handle.read(CHUNK), b""):
                    digest.update(chunk)
                    size += len(chunk)
                    target.write(chunk)
            entries.append({"path": name, "size": size, "sha256": digest.hexdigest()})
    manifest = {
        "schema": SCHEMA,
        "version": version,
        "archive": {
            "name": archive_path.name,
            "size": archive_path.stat().st_size,
            "sha256": sha256_file(archive_path),
        },
        "files": entries,
    }
    manifest_path = out / ("ads-%s.manifest.json" % version)
    write_json(manifest_path, manifest)
    if update:
        update["files"] = [{"path": e["path"], "sha256": "sha256:" + e["sha256"]} for e in entries]
        write_json(out / ("ads-%s.update.json" % version), update)
    return archive_path, manifest_path


def load_manifest(path):
    try:
        manifest = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise PackageError("não foi possível ler o manifesto: %s" % error) from error
    if not isinstance(manifest, dict) or set(manifest) != {"schema", "version", "archive", "files"}:
        raise PackageError("manifesto com chaves inesperadas")
    if manifest["schema"] != SCHEMA:
        raise PackageError("esquema desconhecido: %r" % (manifest["schema"],))
    check_version(manifest["version"])
    archive = manifest["archive"]
    if not isinstance(archive, dict) or set(archive) != {"name", "size", "sha256"}:
        raise PackageError("seção archive inválida")
    files = manifest["files"]
    if not isinstance(files, list) or not files:
        raise PackageError("o manifesto não lista arquivos")
    seen = set()
    for entry in files:
        if not isinstance(entry, dict) or set(entry) != {"path", "size", "sha256"}:
            raise PackageError("entrada de arquivo inválida")
        check_entry_path(entry["path"])
        if entry["path"] in seen:
            raise PackageError("caminho repetido no manifesto: %s" % entry["path"])
        seen.add(entry["path"])
        if not isinstance(entry["size"], int) or isinstance(entry["size"], bool) or entry["size"] < 0:
            raise PackageError("tamanho inválido: %s" % entry["path"])
    for item in [archive] + files:
        if not isinstance(item["sha256"], str) or not re.fullmatch(r"[0-9a-f]{64}", item["sha256"]):
            raise PackageError("SHA-256 inválido no manifesto")
    return manifest


def verify(manifest_path, archive_path):
    manifest = load_manifest(manifest_path)
    archive_path = Path(archive_path)
    expected = manifest["archive"]
    if not archive_path.is_file():
        raise PackageError("pacote ausente: %s" % archive_path)
    if archive_path.stat().st_size != expected["size"] or sha256_file(archive_path) != expected["sha256"]:
        raise PackageError("o pacote não bate com o manifesto (tamanho ou SHA-256)")
    wanted = {entry["path"]: entry for entry in manifest["files"]}
    try:
        with zipfile.ZipFile(archive_path) as archive:
            infos = archive.infolist()
            names = [info.filename for info in infos]
            if len(names) != len(set(names)):
                raise PackageError("entrada repetida no pacote")
            for name in names:
                check_entry_path(name)
            if set(names) != set(wanted):
                extra = sorted(set(names) - set(wanted))
                missing = sorted(set(wanted) - set(names))
                raise PackageError("entradas divergem do manifesto (a mais: %s; a menos: %s)" % (extra, missing))
            for info in infos:
                digest = hashlib.sha256()
                size = 0
                with archive.open(info) as handle:
                    for chunk in iter(lambda: handle.read(CHUNK), b""):
                        digest.update(chunk)
                        size += len(chunk)
                entry = wanted[info.filename]
                if size != entry["size"] or digest.hexdigest() != entry["sha256"]:
                    raise PackageError("conteúdo diverge do manifesto: %s" % info.filename)
    except zipfile.BadZipFile as error:
        raise PackageError("pacote ilegível: %s" % error) from error
    return manifest


def verify_directory(manifest_path, root):
    manifest = load_manifest(manifest_path)
    root = Path(root)
    if root.is_symlink() or not root.is_dir():
        raise PackageError("pasta do pacote ausente ou inválida: %s" % root)
    base = root.resolve()
    wanted = {entry["path"]: entry for entry in manifest["files"]}
    found = set()
    def walk_error(error):
        raise PackageError("não foi possível enumerar a pasta do pacote: %s" % error)

    for current, dirs, names in os.walk(base, topdown=True, onerror=walk_error, followlinks=False):
        for name in dirs + names:
            full = Path(current) / name
            if full.is_symlink():
                raise PackageError("link simbólico no pacote: %s" % full.relative_to(base).as_posix())
        for name in names:
            found.add((Path(current) / name).relative_to(base).as_posix())
    if found != set(wanted):
        raise PackageError(
            "arquivos divergem do manifesto (a mais: %s; a menos: %s)" % (sorted(found - set(wanted)), sorted(set(wanted) - found))
        )
    for name, entry in wanted.items():
        path = base.joinpath(*name.split("/"))
        if base not in path.resolve().parents or not path.is_file():
            raise PackageError("caminho fora da pasta do pacote: %s" % name)
        try:
            matches = path.stat().st_size == entry["size"] and sha256_file(path) == entry["sha256"]
        except OSError as error:
            raise PackageError("não foi possível ler o arquivo do pacote %s: %s" % (name, error)) from error
        if not matches:
            raise PackageError("conteúdo diverge do manifesto: %s" % name)
    return manifest


def _validate_component_name(name):
    """Valida que o nome do componente é apenas um arquivo na raiz (sem separador de caminho)."""
    if not isinstance(name, str) or not name:
        raise PackageError("nome de componente inválido: vazio")
    if "/" in name or "\\" in name:
        raise PackageError("nome de componente inválido: %r (não use separador de caminho)" % (name,))
    if ".." in name:
        raise PackageError("nome de componente inválido: %r (não use '..')" % (name,))
    if PurePosixPath(name).is_absolute() or re.match(r"^[A-Za-z]:", name):
        raise PackageError("nome de componente inválido: %r (não use caminho absoluto)" % (name,))


def stage(source, out, components):
    source, out = Path(source), Path(out)
    binaries = []
    seen = set()
    for component in components:
        _validate_component_name(component)
        name = component + EXE_SUFFIX
        check_update_path(name)
        if name.lower() in seen:
            raise PackageError("componente repetido: %s" % name)
        seen.add(name.lower())
        binary = source / name
        try:
            info = binary.lstat()
        except FileNotFoundError as error:
            raise PackageError("binário ausente: %s" % name) from error
        if not stat.S_ISREG(info.st_mode) or info.st_size == 0:
            raise PackageError("binário vazio ou inválido: %s" % name)
        binaries.append(binary)
    try:
        out.mkdir()
    except FileExistsError as error:
        raise PackageError("a pasta para os binários já existe: %s" % out) from error
    for binary in binaries:
        shutil.copyfile(binary, out / binary.name)


def check_inventory(manifest, components=WINDOWS_COMPONENTS, suffix=EXE_SUFFIX):
    """Falha se algum componente obrigatório não estiver na raiz do pacote ou estiver vazio."""
    if not components:
        raise PackageError("a lista de componentes obrigatórios está vazia")
    for name in components:
        _validate_component_name(name)
    sizes = {entry["path"]: entry["size"] for entry in manifest["files"]}
    wanted = [name + suffix for name in components]
    missing = [name for name in wanted if name not in sizes]
    empty = [name for name in wanted if sizes.get(name) == 0]
    if missing or empty:
        raise PackageError("inventário incompleto (ausentes: %s; vazios: %s)" % (missing, empty))
    return wanted


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    stage_parser = sub.add_parser("stage")
    stage_parser.add_argument("--source", required=True)
    stage_parser.add_argument("--out", required=True)
    stage_parser.add_argument("--component", action="append", required=True)
    build_parser = sub.add_parser("build")
    build_parser.add_argument("--source", required=True)
    build_parser.add_argument("--version", required=True)
    build_parser.add_argument("--out", required=True)
    build_parser.add_argument("--commit")
    build_parser.add_argument("--created-at")
    verify_parser = sub.add_parser("verify")
    verify_parser.add_argument("--manifest", required=True)
    verify_parser.add_argument("--archive", required=True)
    dir_parser = sub.add_parser("verify-dir")
    dir_parser.add_argument("--manifest", required=True)
    dir_parser.add_argument("--dir", required=True)
    inventory_parser = sub.add_parser("inventory")
    inventory_parser.add_argument("--manifest", required=True)
    inventory_parser.add_argument("--component", action="append")
    args = parser.parse_args(argv)
    try:
        if args.command == "stage":
            stage(args.source, args.out, args.component)
        elif args.command == "build":
            archive, manifest = build(args.source, args.version, args.out, args.commit, args.created_at)
            verify(manifest, archive)
            print("pacote: %s\nmanifesto: %s" % (archive, manifest))
            if args.commit is not None:
                print("manifesto de atualização: %s" % (archive.parent / ("ads-%s.update.json" % args.version)))
        elif args.command == "inventory":
            found = check_inventory(load_manifest(args.manifest), tuple(args.component or WINDOWS_COMPONENTS))
            print("inventário completo: %s" % ", ".join(found))
        elif args.command == "verify-dir":
            result = verify_directory(args.manifest, args.dir)
            print("conferido: %d arquivos, versão %s" % (len(result["files"]), result["version"]))
        else:
            result = verify(args.manifest, args.archive)
            print("conferido: %d arquivos, versão %s" % (len(result["files"]), result["version"]))
    except PackageError as error:
        print("erro: %s" % error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
