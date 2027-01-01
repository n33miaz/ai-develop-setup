"""Monta o pacote versionado e o manifesto com SHA-256 por arquivo (ADR 0029, ADR 0015).

  python3 tools/package/build_package.py stage --source PASTA --out PASTA_NOVA --component NOME ...
  python3 tools/package/build_package.py build --source PASTA --version V --out PASTA_SAIDA
      [--commit SHA --created-at INSTANTE]
  python3 tools/package/build_package.py verify --manifest ARQUIVO --archive ARQUIVO
  python3 tools/package/build_package.py verify-dir --manifest ARQUIVO --dir PASTA
  python3 tools/package/build_package.py inventory --manifest ARQUIVO [--component NOME ...]
  python3 tools/package/build_package.py sign --manifest ARQUIVO --private-key ARQUIVO [--suffix .sig]
  python3 tools/package/build_package.py verify-sig --manifest ARQUIVO --public-key ARQUIVO [--suffix .sig]
  python3 tools/package/build_package.py public-key --private-key ARQUIVO

`stage` copia para uma pasta nova só os executáveis Windows não vazios pedidos por `--component`, um nome sem `.exe`
por opção. `build` grava `ads-<versão>.zip` e `ads-<versão>.manifest.json` na pasta de saída (que tem de estar vazia ou não
existir e ficar fora da pasta de origem). O zip é determinístico: mesma entrada, mesmos bytes. `verify` reabre o zip e
falha se o arquivo, uma entrada, um tamanho ou um hash divergir do manifesto.
Com `--commit` (40 hexadecimais minúsculos) e `--created-at` (instante UTC do contrato), sempre os dois juntos, grava
também `ads-<versão>.update.json` (`urn:ads:record:update-manifest:1`), o manifesto que o lançador lê (por padrão, ao lado
da pasta `ads-<versão>` onde o zip foi extraído), e recusa antes
de gravar qualquer coisa os caminhos fora de `urn:ads:common:relpath:1`, os que o lançador recusa
(`crates/launcher/src/verify.rs`), os que só diferem em maiúsculas e os que o Windows não extrai (componente com mais de
255 caracteres, ou caminho que é arquivo e pasta).
`verify-dir` faz a mesma conferência numa pasta já extraída, antes de qualquer passo de instalação: recusa arquivo
faltando, sobrando, de tamanho ou hash diferente, link simbólico e caminho que escape da pasta. Mantenha o manifesto
fora da pasta. `inventory` confere que o manifesto lista, na raiz do pacote, o lançador, o daemon, o host, a casca e os programas da
linha de status e do hook de papel do Windows (`WINDOWS_COMPONENTS`; `--component` troca a lista).
`sign` grava ao lado do manifesto de atualização a assinatura Ed25519 dos bytes exatos dele (64 bytes em base64 padrão,
uma linha) em `<manifesto><sufixo>`, o formato que `crates/launcher/src/verify.rs` confere; `--suffix` vale `.sig`, o
padrão de `manifest_signature_suffix` em `defaults/installer.toml`. A chave privada é a semente de 32 bytes em base64
padrão, uma linha, lida só do arquivo dado em `--private-key` (fora do repositório; nunca é impressa nem aparece em
mensagem de erro). `build --private-key ARQUIVO` assina o manifesto de atualização na mesma execução e exige
`--commit`; sem a opção, nada é assinado. `verify-sig` confere a assinatura com a chave pública (32 bytes em base64,
uma linha) pela mesma regra estrita do lançador. `public-key` imprime a chave pública da chave privada dada.
O workflow `release-draft.yml` não usa `sign`: assina o manifesto com `openssl`, sem executar código do repositório.
Erro de entrada ou de conferência termina com código 1.
"""

import argparse
import base64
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
VERSION_MAX = 64
WINDOWS_COMPONENTS = ("ads-launcher", "ads-daemon", "ads-ptyhost", "ads-shell", "ads-status-line", "ads-role-hook")
EXE_SUFFIX = ".exe"
FIXED_TIME =(1980, 1, 1, 0, 0, 0)
CHUNK = 1 << 20
COMMIT = re.compile(r"[0-9a-f]{40}")
TIMESTAMP = re.compile(r"([0-9]{4})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.[0-9]{1,6})?Z")
RELPATH = re.compile(r"[A-Za-z0-9._-][A-Za-z0-9._/-]*")
RELPATH_MAX = 260
COMPONENT_MAX = 255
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
    if not isinstance(version, str) or len(version) > VERSION_MAX or not SEMVER.fullmatch(version):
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
    parts = name.split("/")
    too_long = len(name) > RELPATH_MAX or max(map(len, parts)) > COMPONENT_MAX
    if too_long or not RELPATH.fullmatch(name) or any(map(launcher_refuses, parts)):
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


def build(source, version, out, commit=None, created_at=None, private_key=None):
    check_version(version)
    if private_key is not None and commit is None:
        raise PackageError("--private-key exige --commit e --created-at")
    update = None if commit is None and created_at is None else update_header(commit, created_at)
    if private_key is not None:
        _read_key_line(private_key, "chave privada", 32, private=True)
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
        for name, _ in files:
            if not listed.isdisjoint(map(str, PurePosixPath(name.lower()).parents)):
                raise PackageError("caminho com pasta que também é arquivo, sem diferenciar maiúsculas: %r" % (name,))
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
        if private_key is not None:
            sign_manifest(out / ("ads-%s.update.json" % version), private_key)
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


# Ed25519 (RFC 8032) em Python puro: a ferramenta não depende de pacote externo. O manifesto é pequeno, então a
# velocidade não importa. A conferência segue a regra estrita do lançador (`verify_strict`).
_P = 2**255 - 19
_L = 2**252 + 27742317777372353535851937790883648493
_D = -121665 * pow(121666, _P - 2, _P) % _P
_I = pow(2, (_P - 1) // 4, _P)
SIGNATURE_SUFFIX = ".sig"
KEY_FILE_MAX = 1024


def _recover_x(y, sign):
    if y >= _P:
        return None
    x2 = (y * y - 1) * pow(_D * y * y + 1, _P - 2, _P) % _P
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (_P + 3) // 8, _P)
    if (x * x - x2) % _P:
        x = x * _I % _P
    if (x * x - x2) % _P:
        return None
    return _P - x if x & 1 != sign else x


_BASE_Y = 4 * pow(5, _P - 2, _P) % _P
_BASE = (_recover_x(_BASE_Y, 0), _BASE_Y, 1, _recover_x(_BASE_Y, 0) * _BASE_Y % _P)
_ZERO = (0, 1, 1, 0)


def _add(a, b):
    a1 = (a[1] - a[0]) * (b[1] - b[0]) % _P
    b1 = (a[1] + a[0]) * (b[1] + b[0]) % _P
    c = 2 * a[3] * b[3] * _D % _P
    d = 2 * a[2] * b[2] % _P
    e, f, g, h = b1 - a1, d - c, d + c, b1 + a1
    return (e * f % _P, g * h % _P, f * g % _P, e * h % _P)


def _mul(scalar, point):
    result = _ZERO
    while scalar:
        if scalar & 1:
            result = _add(result, point)
        point = _add(point, point)
        scalar >>= 1
    return result


def _equal(a, b):
    return (a[0] * b[2] - b[0] * a[2]) % _P == 0 and (a[1] * b[2] - b[1] * a[2]) % _P == 0


def _encode(point):
    zinv = pow(point[2], _P - 2, _P)
    x, y = point[0] * zinv % _P, point[1] * zinv % _P
    return (y | ((x & 1) << 255)).to_bytes(32, "little")


def _decode(data):
    """Ponto de 32 bytes na forma canônica, ou None."""
    value = int.from_bytes(data, "little")
    y, sign = value & ((1 << 255) - 1), value >> 255
    x = _recover_x(y, sign)
    return None if x is None else (x, y, 1, x * y % _P)


def _small_order(point):
    for _ in range(3):
        point = _add(point, point)
    return _equal(point, _ZERO)


def _hash_int(*parts):
    return int.from_bytes(hashlib.sha512(b"".join(parts)).digest(), "little")


def _expand(seed):
    digest = hashlib.sha512(seed).digest()
    scalar = int.from_bytes(digest[:32], "little")
    scalar &= (1 << 254) - 8
    scalar |= 1 << 254
    return scalar, digest[32:]


def ed25519_public_key(seed):
    return _encode(_mul(_expand(seed)[0], _BASE))


def ed25519_sign(seed, message):
    scalar, prefix = _expand(seed)
    public = _encode(_mul(scalar, _BASE))
    r = _hash_int(prefix, message) % _L
    r_point = _encode(_mul(r, _BASE))
    s = (r + _hash_int(r_point, public, message) * scalar) % _L
    return r_point + s.to_bytes(32, "little")


def ed25519_verify(public, message, signature):
    """Falso para assinatura malformada, S fora da faixa, ponto não canônico ou de ordem pequena, ou que não confere."""
    if len(public) != 32 or len(signature) != 64:
        return False
    a_point, r_point = _decode(public), _decode(signature[:32])
    s = int.from_bytes(signature[32:], "little")
    if a_point is None or r_point is None or s >= _L or _small_order(a_point) or _small_order(r_point):
        return False
    k = _hash_int(signature[:32], public, message) % _L
    return _equal(_mul(s, _BASE), _add(r_point, _mul(k, a_point)))


def _read_key_line(path, what, size, private=False):
    """Lê um arquivo regular de uma linha em base64 padrão com `size` bytes; o erro nunca cita o conteúdo."""
    try:
        info = os.stat(path)
        if not stat.S_ISREG(info.st_mode) or info.st_size > KEY_FILE_MAX:
            raise PackageError("%s: arquivo inválido (não regular ou maior que 1 KiB): %s" % (what, path))
        if private and os.name == "posix" and info.st_mode & 0o077:
            raise PackageError("%s: permissões abertas demais (use chmod 600): %s" % (what, path))
        raw = Path(path).read_bytes()
    except OSError as error:
        raise PackageError("%s: não foi possível ler %s (%s)" % (what, path, error.strerror)) from None
    try:
        value = base64.b64decode(raw.strip(), validate=True)
    except ValueError:
        value = b""
    if len(value) != size:
        raise PackageError("%s: o arquivo não traz %d bytes em base64 padrão" % (what, size))
    return value


def _signature_path(manifest, suffix):
    if len(suffix) < 2 or not suffix.startswith(".") or not RELPATH.fullmatch(suffix) or "/" in suffix or launcher_refuses(suffix):
        raise PackageError("sufixo de assinatura inválido: %r" % (suffix,))
    return Path(str(manifest) + suffix)


def sign_manifest(manifest, private_key, suffix=SIGNATURE_SUFFIX):
    """Grava `<manifesto><sufixo>` com a assinatura dos bytes exatos do manifesto de atualização."""
    seed = _read_key_line(private_key, "chave privada", 32, private=True)
    target = _signature_path(manifest, suffix)
    try:
        data = Path(manifest).read_bytes()
    except OSError as error:
        raise PackageError("não foi possível ler o manifesto: %s" % error.strerror) from None
    signature = ed25519_sign(seed, data)
    target.write_text(base64.b64encode(signature).decode("ascii") + "\n", encoding="ascii", newline="\n")
    return target


def verify_signature(manifest, public_key, suffix=SIGNATURE_SUFFIX):
    public = _read_key_line(public_key, "chave pública", 32)
    signature = _read_key_line(_signature_path(manifest, suffix), "assinatura", 64)
    try:
        data = Path(manifest).read_bytes()
    except OSError as error:
        raise PackageError("não foi possível ler o manifesto: %s" % error.strerror) from None
    if not ed25519_verify(public, data, signature):
        raise PackageError("a assinatura não confere com a chave pública")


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
    build_parser.add_argument("--private-key")
    sign_parser = sub.add_parser("sign")
    sign_parser.add_argument("--manifest", required=True)
    sign_parser.add_argument("--private-key", required=True)
    sign_parser.add_argument("--suffix", default=SIGNATURE_SUFFIX)
    sig_parser = sub.add_parser("verify-sig")
    sig_parser.add_argument("--manifest", required=True)
    sig_parser.add_argument("--public-key", required=True)
    sig_parser.add_argument("--suffix", default=SIGNATURE_SUFFIX)
    pub_parser = sub.add_parser("public-key")
    pub_parser.add_argument("--private-key", required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "stage":
            stage(args.source, args.out, args.component)
        elif args.command == "build":
            archive, manifest = build(
                args.source, args.version, args.out, args.commit, args.created_at, args.private_key
            )
            verify(manifest, archive)
            print("pacote: %s\nmanifesto: %s" % (archive, manifest))
            if args.commit is not None:
                print("manifesto de atualização: %s" % (archive.parent / ("ads-%s.update.json" % args.version)))
            if args.private_key is not None:
                print("assinatura: %s%s" % (archive.parent / ("ads-%s.update.json" % args.version), SIGNATURE_SUFFIX))
        elif args.command == "sign":
            print("assinatura: %s" % sign_manifest(args.manifest, args.private_key, args.suffix))
        elif args.command == "verify-sig":
            verify_signature(args.manifest, args.public_key, args.suffix)
            print("assinatura conferida")
        elif args.command == "public-key":
            print(base64.b64encode(ed25519_public_key(_read_key_line(args.private_key, "chave privada", 32, private=True))).decode("ascii"))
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
