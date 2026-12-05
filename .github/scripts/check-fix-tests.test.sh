#!/usr/bin/env bash
# Testes do checador de testes de correção: bash .github/scripts/check-fix-tests.test.sh
# Os arquivos de trabalho ficam em .test-tmp/. Saída 0 = todos passaram.
set -u
export LC_ALL=C

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
checker="$here/check-fix-tests.sh"
tmp="$root/.test-tmp/check-fix-tests"
mkdir -p "$tmp" || exit 2
repo_toml="$root/defaults/devflow.toml"
# A suíte de comportamento usa uma configuração fixa, para não depender dos valores que o repositório escolher.
export ADS_DEVFLOW_TOML="$tmp/fixture.toml"
cat > "$ADS_DEVFLOW_TOML" <<'TOML'
fixes.require_test = true
fixes.detect_regex = '^fix([^[:alnum:]]|$)'
fixes.test_path_regex = '(^|/)tests/|(^|/)tests\.rs$|_tests?\.rs$|(^|/)test_[^/]*\.py$|_test\.py$|\.test\.(ts|tsx|mjs|sh)$|\.spec\.(ts|tsx)$'
fixes.exception_marker = "No regression test:"
TOML

passed=0
failed=0

# run_case <código esperado> <descrição> <título> <branch> <corpo> <arquivos separados por espaço> [toml]
run_case() {
  local want="$1" desc="$2" title="$3" branch="$4" body="$5" files="$6" toml="${7:-$ADS_DEVFLOW_TOML}" rc=0
  printf '%b' "$body" > "$tmp/body.md"
  # shellcheck disable=SC2086
  printf '%s\n' $files > "$tmp/files.txt"
  ADS_DEVFLOW_TOML="$toml" bash "$checker" --title "$title" --branch "$branch" \
    --body-file "$tmp/body.md" --files-file "$tmp/files.txt" > "$tmp/out.txt" 2>&1 || rc=$?
  if [ "$rc" -eq "$want" ]; then
    passed=$((passed + 1)); echo "ok    sai com $want: $desc"
  else
    failed=$((failed + 1)); echo "FALHA esperava saída $want e veio $rc: $desc"; sed 's/^/        /' "$tmp/out.txt"
  fi
}

code="core/src/lib.rs"

# ---- Reprovam
run_case 1 "fix sem teste" "Fix crash on empty input" "fix/12-empty-input" "" "$code docs/a.md"
run_case 1 "fix com prefixo e escopo, sem teste" "fix(core): handle empty input" "feature/x" "" "$code"
run_case 1 "fix só pela branch, sem teste" "Handle empty input" "fix/12-empty-input" "" "$code"
run_case 1 "marcador sem motivo" "Fix crash on empty input" "fix/12-x" "No regression test:\n" "$code"
run_case 1 "marcador só com espaços" "Fix crash on empty input" "fix/12-x" "No regression test:   \n" "$code"
run_case 1 "marcador no meio da frase não vale" "Fix crash" "fix/12-x" "see: No regression test: later\n" "$code"
run_case 1 "caminho parecido com teste não conta" "Fix crash" "fix/12-x" "" "$code core/src/contest.rs docs/latest.md"
run_case 1 "nomes parecidos com teste não contam" "Fix crash" "fix/12-x" "" "$code core/src/attests.rs tools/latest_ci.py tools/contest.py ui/src/a.tsx"

# ---- Passam
run_case 0 "fix com teste em tests/" "Fix crash on empty input" "fix/12-x" "" "$code core/tests/empty.rs"
run_case 0 "fix com _test.rs" "Fix crash" "fix/12-x" "" "$code core/src/empty_test.rs"
run_case 0 "fix com _tests.rs" "Fix crash" "fix/12-x" "" "$code core/src/empty_tests.rs"
run_case 0 "fix com .test.ts" "Fix crash" "fix/12-x" "" "ui/src/a.ts ui/src/a.test.ts"
run_case 0 "fix com .test.mjs" "Fix crash" "fix/12-x" "" "tools/a.test.mjs"
run_case 0 "fix com .test.sh" "Fix crash" "fix/12-x" "" ".github/scripts/a.test.sh"
run_case 0 "fix com .test.tsx" "Fix crash" "fix/12-x" "" "ui/src/components/QueueApprovals.test.tsx"
run_case 0 "fix com tests.rs" "Fix crash" "fix/12-x" "" "crates/core/src/gate/policy/tests.rs"
run_case 0 "fix com test_*.py" "Fix crash" "fix/12-x" "" "tools/test_ci_filter.py"
run_case 0 "fix com *_test.py" "Fix crash" "fix/12-x" "" "tools/ci_filter_test.py"
run_case 0 "fix com .spec.tsx" "Fix crash" "fix/12-x" "" "ui/e2e/a.spec.tsx"
run_case 0 "fix com .spec.ts" "Fix crash" "fix/12-x" "" "ui/e2e/a.spec.ts"
run_case 0 "marcador com motivo" "Fix typo in docs" "fix/12-x" "Summary\nNo regression test: docs only\n" "docs/a.md"
run_case 0 "marcador com motivo e CRLF" "Fix typo in docs" "fix/12-x" "No regression test: ci only\r\n" ".github/workflows/ci.yml"
run_case 0 "título que só começa com letras de fix" "Fixture loader for tests" "feature/12-x" "" "$code"
run_case 0 "não é correção" "Add event envelope" "feature/12-event" "" "$code"
run_case 0 "refactor numa branch comum" "Split the gate module" "refactor/12-gate" "" "$code"

# ---- Configuração
off_cfg="$tmp/off.toml"
sed 's/^fixes\.require_test = .*/fixes.require_test = false/' "$ADS_DEVFLOW_TOML" > "$off_cfg" || exit 2
run_case 0 "require_test = false desliga" "Fix crash" "fix/12-x" "" "$code" "$off_cfg"

marker_cfg="$tmp/marker.toml"
sed 's/^fixes\.exception_marker = .*/fixes.exception_marker = "Sem teste:"/' "$ADS_DEVFLOW_TOML" > "$marker_cfg" || exit 2
run_case 0 "marcador configurável" "Fix typo" "fix/12-x" "Sem teste: so documentacao\n" "docs/a.md" "$marker_cfg"
run_case 1 "marcador padrão não vale com outro configurado" "Fix typo" "fix/12-x" "No regression test: docs\n" "docs/a.md" "$marker_cfg"

detect_cfg="$tmp/detect.toml"
sed "s/^fixes\.detect_regex = .*/fixes.detect_regex = '^bug'/" "$ADS_DEVFLOW_TOML" > "$detect_cfg" || exit 2
run_case 1 "detect_regex configurável pega" "Bug in parser" "feature/x" "" "$code" "$detect_cfg"
run_case 0 "detect_regex configurável solta fix" "Fix crash" "fix/12-x" "" "$code" "$detect_cfg"

path_cfg="$tmp/path.toml"
sed "s/^fixes\.test_path_regex = .*/fixes.test_path_regex = '^checks\\/'/" "$ADS_DEVFLOW_TOML" > "$path_cfg" || exit 2
run_case 0 "test_path_regex configurável" "Fix crash" "fix/12-x" "" "checks/a.rs" "$path_cfg"
run_case 1 "test_path_regex configurável recusa o padrão antigo" "Fix crash" "fix/12-x" "" "core/tests/a.rs" "$path_cfg"

bad_cfg="$tmp/bad-bool.toml"
sed 's/^fixes\.require_test = .*/fixes.require_test = "yes"/' "$ADS_DEVFLOW_TOML" > "$bad_cfg" || exit 2
run_case 2 "booleano inválido é erro de configuração" "Fix crash" "fix/12-x" "" "core/tests/a.rs" "$bad_cfg"
bad_re="$tmp/bad-regex.toml"
sed "s/^fixes\.detect_regex = .*/fixes.detect_regex = '(fix'/" "$ADS_DEVFLOW_TOML" > "$bad_re" || exit 2
run_case 2 "regex que não compila é erro de configuração" "Fix crash" "fix/12-x" "" "core/tests/a.rs" "$bad_re"
no_keys="$tmp/no-keys.toml"
grep -v '^fixes\.' "$ADS_DEVFLOW_TOML" > "$no_keys"
run_case 1 "chave ausente cai no padrão embutido" "Fix crash" "fix/12-x" "" "$code" "$no_keys"
for f in ui/src/components/QueueApprovals.test.tsx crates/core/src/gate/policy/tests.rs tools/test_ci_filter.py; do
  run_case 0 "padrão embutido reconhece $f" "Fix crash" "fix/12-x" "" "$f" "$no_keys"
  run_case 0 "devflow.toml do repositório reconhece $f" "Fix crash" "fix/12-x" "" "$f" "$repo_toml"
done

for key in detect_regex test_path_regex exception_marker; do
  nonstr="$tmp/nonstring-$key.toml"
  sed "s/^fixes\.$key = .*/fixes.$key = true/" "$ADS_DEVFLOW_TOML" > "$nonstr" || exit 2
  run_case 2 "$key sem aspas é erro de configuração" "Fix crash" "fix/12-x" "" "core/tests/a.rs" "$nonstr"
  grep -q "fixes.$key" "$tmp/out.txt" || { failed=$((failed + 1)); echo "FALHA a mensagem não cita fixes.$key"; }
done

# ---- Modo git: só arquivo adicionado, alterado ou renomeado conta (apagar teste não conta)
repo="$tmp/repo.$$"
mkdir -p "$repo" && cd "$repo" || exit 2
git init -q . && git config user.email t@example.org && git config user.name t && git config commit.gpgsign false
mkdir -p core/tests && echo a > core/tests/old.rs && echo a > core/a.rs && git add -A && git commit -q -m base
base="$(git rev-parse HEAD)"
git rm -q core/tests/old.rs && echo b > core/a.rs && git commit -qam "remove test"
head_del="$(git rev-parse HEAD)"
mkdir -p core/tests && echo c > core/tests/new.rs && git add -A && git commit -q -m "add test"
head_add="$(git rev-parse HEAD)"
git_case() { # <esperado> <descrição> <head>
  local rc=0
  : > "$tmp/body.md"
  bash "$checker" --title "Fix crash" --branch "fix/1-x" --body-file "$tmp/body.md" "$base" "$3" > "$tmp/out.txt" 2>&1 || rc=$?
  if [ "$rc" -eq "$1" ]; then
    passed=$((passed + 1)); echo "ok    sai com $1: $2"
  else
    failed=$((failed + 1)); echo "FALHA esperava saída $1 e veio $rc: $2"; sed 's/^/        /' "$tmp/out.txt"
  fi
}
git_case 1 "git: teste apagado não conta" "$head_del"
git_case 0 "git: teste adicionado conta" "$head_add"
cd "$root" || exit 2

echo
echo "$passed passaram, $failed falharam"
[ "$failed" -eq 0 ]
