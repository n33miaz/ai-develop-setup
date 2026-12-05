#!/usr/bin/env bash
# Reprova PR de correção que não adiciona nem altera nenhum arquivo de teste.
#
#   check-fix-tests.sh --title <título> [--branch <nome>] [--body-file <arquivo>] <base> <head>
#   check-fix-tests.sh --title <título> [--branch <nome>] [--body-file <arquivo>] --files-file <arquivo>
#       O diff vem de base..head (arquivos adicionados, alterados ou renomeados) ou de uma lista, um caminho por linha.
#
# As regras ficam em defaults/devflow.toml (chaves `fixes.*`, P8); o arquivo pode ser trocado por ADS_DEVFLOW_TOML.
# Saída 0 = ok ou não é correção; 1 = correção sem teste; 2 = erro de uso ou de configuração.
set -u
export LC_ALL=C

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cfg="${ADS_DEVFLOW_TOML:-$here/../../defaults/devflow.toml}"
# shellcheck source=lib-devflow.sh
. "$here/lib-devflow.sh"

usage="uso: check-fix-tests.sh --title <título> [--branch <nome>] [--body-file <arquivo>] (<base> <head> | --files-file <arquivo>)"
title="" branch="" body_file="" files_file="" base="" head=""
have_title=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --title) [ "$#" -ge 2 ] || { echo "$usage" >&2; exit 2; }; title="$2"; have_title=1; shift 2 ;;
    --branch) [ "$#" -ge 2 ] || { echo "$usage" >&2; exit 2; }; branch="$2"; shift 2 ;;
    --body-file) [ "$#" -ge 2 ] || { echo "$usage" >&2; exit 2; }; body_file="$2"; shift 2 ;;
    --files-file) [ "$#" -ge 2 ] || { echo "$usage" >&2; exit 2; }; files_file="$2"; shift 2 ;;
    -*) echo "$usage" >&2; exit 2 ;;
    *)
      if [ -z "$base" ]; then base="$1"; elif [ -z "$head" ]; then head="$1"; else echo "$usage" >&2; exit 2; fi
      shift
      ;;
  esac
done
[ "$have_title" -eq 1 ] || { echo "$usage" >&2; exit 2; }
if [ -z "$files_file" ] && { [ -z "$base" ] || [ -z "$head" ]; }; then echo "$usage" >&2; exit 2; fi
if [ ! -r "$cfg" ]; then
  echo "erro: arquivo de parâmetros não encontrado: $cfg" >&2
  exit 2
fi

regex_ok() { # <regex estendida>: compila?
  local rc=0
  printf '' | grep -Eq -- "$1" 2> /dev/null || rc=$?
  [ "$rc" -le 1 ]
}

# ---- Configuração (chave ausente cai no padrão embutido, que repete o devflow.toml)
raw="$(cfg_raw fixes.require_test)"
case "${raw:-true}" in
  true | false) require="${raw:-true}" ;;
  *) echo "erro de configuração: fixes.require_test: esperado true ou false, sem aspas." >&2; exit 2 ;;
esac
detect_re="$(cfg_str fixes.detect_regex '^fix([^[:alnum:]]|$)')"
path_re="$(cfg_str fixes.test_path_regex '(^|/)tests/|(^|/)tests\.rs$|_tests?\.rs$|(^|/)test_[^/]*\.py$|_test\.py$|\.test\.(ts|tsx|mjs|sh)$|\.spec\.(ts|tsx)$')"
marker="$(cfg_str fixes.exception_marker 'No regression test:')"
for key in detect_regex test_path_regex exception_marker; do
  v="$(cfg_raw "fixes.$key")"
  case "$v" in
    "" | \"* | \'*) ;;
    *) echo "erro de configuração: fixes.$key: esperado texto entre aspas." >&2; exit 2 ;;
  esac
done
for pair in "detect_regex:$detect_re" "test_path_regex:$path_re"; do
  if [ -z "${pair#*:}" ] || ! regex_ok "${pair#*:}"; then
    echo "erro de configuração: fixes.${pair%%:*}: expressão regular vazia ou inválida." >&2
    exit 2
  fi
done
if [ -z "$marker" ]; then
  echo "erro de configuração: fixes.exception_marker: texto vazio." >&2
  exit 2
fi

[ "$require" = "true" ] || exit 0

# ---- É correção?
is_fix=0
if printf '%s\n' "$title" | grep -Eiq -- "$detect_re"; then is_fix=1; fi
if [ -n "$branch" ] && printf '%s\n' "$branch" | grep -Eiq -- "$detect_re"; then is_fix=1; fi
[ "$is_fix" -eq 1 ] || exit 0

# ---- Arquivos do diff
if [ -n "$files_file" ]; then
  [ -r "$files_file" ] || { echo "erro: arquivo ilegível: $files_file" >&2; exit 2; }
  files="$(cat "$files_file")"
else
  files="$(git diff --name-only --diff-filter=AMR "$base...$head")" || { echo "erro: não foi possível calcular o diff $base...$head" >&2; exit 2; }
fi
if printf '%s\n' "$files" | grep -Eq -- "$path_re"; then
  exit 0
fi

# ---- Isenção: linha do corpo que começa com a marca e traz um motivo
if [ -n "$body_file" ]; then
  [ -r "$body_file" ] || { echo "erro: arquivo ilegível: $body_file" >&2; exit 2; }
  while IFS= read -r line || [ -n "$line" ]; do
    line="${line%$'\r'}"
    line="${line#"${line%%[![:space:]]*}"}"
    case "$line" in
      "$marker"*)
        reason="${line#"$marker"}"
        reason="${reason#"${reason%%[![:space:]]*}"}"
        [ -n "$reason" ] && exit 0
        ;;
    esac
  done < "$body_file"
fi

msg="Fix PR without a regression test: the diff adds or changes no test file. Add a test that fails without the fix (a path matching fixes.test_path_regex in defaults/devflow.toml), or, only for a fix that cannot have one (docs or CI only), add a PR body line starting with \"$marker\" followed by the reason."
if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
  echo "::error::$msg"
else
  echo "erro: $msg" >&2
fi
exit 1
