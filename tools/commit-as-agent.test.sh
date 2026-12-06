#!/usr/bin/env bash
# Tests for tools/commit-as-agent.sh: bash tools/commit-as-agent.test.sh
# Each case runs in a throwaway repository under .test-tmp/ with a fixture config,
# so the real agent identities of the machine are never used. Exit 0 = all passed.
set -u
export LC_ALL=C

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
tmp="$root/.test-tmp/commit-as-agent"
mkdir -p "$tmp" || exit 2

fixture_agent_one="Agent One <11+agent-one@users.noreply.github.com>"
fixture_agent_two="Agent Two <22+agent-two@users.noreply.github.com>"
fixture_owner="Maintainer <33+maintainer@users.noreply.github.com>"
other_ident_name="Someone Else"
other_ident_email="44+someone@users.noreply.github.com"

# Fixture config: the real defaults with only the identities replaced.
base_cfg="$tmp/agent-author.toml"
sed -e "s|^agent.claude = .*|agent.claude = \"$fixture_agent_one\"|" \
    -e "s|^agent.codex = .*|agent.codex = \"$fixture_agent_two\"|" \
    -e "s|^coauthor.owner = .*|coauthor.owner = \"$fixture_owner\"|" \
    -e 's|^coauthors.allowed = .*|coauthors.allowed = ["33+maintainer@users.noreply.github.com"]|' \
    -e 's|^ai_attribution = .*|ai_attribution = "agent-author"|' \
    "$root/defaults/devflow.toml" > "$base_cfg" || exit 2
grep -q "^agent.claude = \"$fixture_agent_one\"" "$base_cfg" || { echo "fixture config was not generated"; exit 2; }

passed=0
failed=0
ok() { passed=$((passed + 1)); echo "ok    $1"; }
bad() { failed=$((failed + 1)); echo "FAIL  $1"; [ -f "$tmp/out.txt" ] && sed 's/^/        /' "$tmp/out.txt"; }

# new_repo <name> [hooks: on|off]: prints the path of a fresh repository that holds a
# copy of the helper, the hook and the checker, with one file staged.
new_repo() {
  local repo
  repo="$(mktemp -d "$tmp/$1.XXXXXX")" || return 1
  mkdir -p "$repo/tools" "$repo/.githooks" "$repo/.github/scripts" || return 1
  cp "$root/tools/commit-as-agent.sh" "$repo/tools/" &&
    cp "$root/.githooks/commit-msg" "$repo/.githooks/" &&
    cp "$root/.github/scripts/check-commits.sh" "$root/.github/scripts/lib-devflow.sh" "$repo/.github/scripts/" || return 1
  (
    cd "$repo" || exit 1
    while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)
    git init -q --template= -b develop &&
      git config user.name "$other_ident_name" &&
      git config user.email "$other_ident_email" &&
      git config commit.gpgsign false &&
      git config core.autocrlf false &&
      { [ "${2:-on}" = off ] || git config core.hooksPath .githooks; } &&
      git checkout -q -b fix/1-sample-branch &&
      echo content > file.txt &&
      git add file.txt
  ) || return 1
  printf '%s' "$repo"
}

# in_repo <repo> <env assignments...> -- <command...>: runs with a clean git environment.
in_repo() {
  local repo="$1"; shift
  (
    cd "$repo" || exit 1
    while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)
    unset GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL ADS_AI_AUTHOR
    export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$repo/gitconfig"
    export ADS_DEVFLOW_TOML="${CFG:-$base_cfg}"
    "$@"
  ) > "$tmp/out.txt" 2>&1
}

commit_count() { git -C "$1" rev-list --count HEAD 2>/dev/null || echo 0; }

# ---- Happy path: both agents, identity from the config, owner as co-author, sign-off.
for pair in "claude:$fixture_agent_one" "codex:$fixture_agent_two"; do
  who="${pair%%:*}"; ident="${pair#*:}"
  repo="$(new_repo "happy-$who")" || { bad "setup happy-$who"; continue; }
  if in_repo "$repo" bash tools/commit-as-agent.sh "$who" "test(tools): add sample file" &&
     [ "$(git -C "$repo" log -1 --format='%an <%ae>')" = "$ident" ] &&
     [ "$(git -C "$repo" log -1 --format='%cn <%ce>')" = "$ident" ] &&
     git -C "$repo" log -1 --format=%B | grep -Fxq "Co-authored-by: $fixture_owner" &&
     git -C "$repo" log -1 --format=%B | grep -Fxq "Signed-off-by: $ident" &&
     [ "$(git -C "$repo" log -1 --format=%s)" = "test(tools): add sample file" ]; then
    ok "$who: author and committer are agent.$who, owner is co-author, sign-off present"
  else bad "$who: happy path"; fi
done

repo="$(new_repo inherited-git-env-target)" || exit 2
caller="$(new_repo inherited-git-env-caller)" || exit 2
rc=0
in_repo "$caller" env GIT_DIR="$caller/.git" GIT_WORK_TREE="$caller" \
  GIT_INDEX_FILE="$caller/.git/index" GIT_OBJECT_DIRECTORY="$caller/.git/objects" \
  GIT_ALTERNATE_OBJECT_DIRECTORIES="$repo/.git/objects" \
  bash "$repo/tools/commit-as-agent.sh" claude "test(tools): add sample file" || rc=$?
repo_commits="$(commit_count "$repo")"
caller_commits="$(commit_count "$caller")"
if [ "$rc" -eq 0 ] && [ "$repo_commits" -eq 1 ] && [ "$caller_commits" -eq 0 ]; then
  ok "inherited-git-repository-env"
else
  bad "inherited-git-repository-env (helper exit $rc, target commits $repo_commits, caller commits $caller_commits)"
fi

# ---- Identity that does not match agent.<who>: the hook refuses and nothing is committed.
repo="$(new_repo mismatch-author)" || bad "setup mismatch-author"
if ! in_repo "$repo" env ADS_AI_AUTHOR=claude git commit -q -m "test(tools): add sample file" &&
   [ "$(commit_count "$repo")" -eq 0 ] && grep -q 'agent.claude' "$tmp/out.txt"; then
  ok "refuses a commit whose author is not agent.claude (default identity)"
else bad "author mismatch"; fi

repo="$(new_repo mismatch-other-agent)" || bad "setup mismatch-other-agent"
if ! in_repo "$repo" env ADS_AI_AUTHOR=claude GIT_AUTHOR_NAME="Agent Two" GIT_AUTHOR_EMAIL="22+agent-two@users.noreply.github.com" \
     GIT_COMMITTER_NAME="Agent Two" GIT_COMMITTER_EMAIL="22+agent-two@users.noreply.github.com" \
     git commit -q -m "test(tools): add sample file" &&
   [ "$(commit_count "$repo")" -eq 0 ]; then
  ok "refuses claude authorship under the identity of agent.codex"
else bad "other agent identity"; fi

repo="$(new_repo mismatch-committer)" || bad "setup mismatch-committer"
if ! in_repo "$repo" env ADS_AI_AUTHOR=claude GIT_AUTHOR_NAME="Agent One" GIT_AUTHOR_EMAIL="11+agent-one@users.noreply.github.com" \
     git commit -q -m "test(tools): add sample file" &&
   [ "$(commit_count "$repo")" -eq 0 ]; then
  ok "refuses a commit whose committer is not agent.claude"
else bad "committer mismatch"; fi

# The helper itself cannot build an identity when agent.<who> is missing or malformed.
for variant in missing malformed; do
  repo="$(new_repo "helper-$variant")" || { bad "setup helper-$variant"; continue; }
  if [ "$variant" = missing ]; then sed '/^agent\.claude = /d' "$base_cfg" > "$tmp/$variant.toml"
  else sed 's|^agent.claude = .*|agent.claude = "Agent One without email"|' "$base_cfg" > "$tmp/$variant.toml"; fi
  if ! CFG="$tmp/$variant.toml" in_repo "$repo" bash tools/commit-as-agent.sh claude "test(tools): add sample file" &&
     [ "$(commit_count "$repo")" -eq 0 ]; then
    ok "helper refuses when agent.claude is $variant"
  else bad "helper with agent.claude $variant"; fi
done

# ---- Invalid ADS_AI_AUTHOR.
repo="$(new_repo invalid-arg)" || bad "setup invalid-arg"
if ! in_repo "$repo" bash tools/commit-as-agent.sh gemini "test(tools): add sample file" &&
   [ "$(commit_count "$repo")" -eq 0 ] && grep -q 'gemini' "$tmp/out.txt"; then
  ok "helper refuses an unknown tool name"
else bad "invalid helper argument"; fi

for invalid in bogus 'claude;codex' '../x'; do
  repo="$(new_repo invalid-env)" || { bad "setup invalid-env"; continue; }
  if ! in_repo "$repo" env ADS_AI_AUTHOR="$invalid" GIT_AUTHOR_NAME="Agent One" GIT_AUTHOR_EMAIL="11+agent-one@users.noreply.github.com" \
       GIT_COMMITTER_NAME="Agent One" GIT_COMMITTER_EMAIL="11+agent-one@users.noreply.github.com" \
       git commit -q -m "test(tools): add sample file" &&
     [ "$(commit_count "$repo")" -eq 0 ] && grep -q 'ADS_AI_AUTHOR' "$tmp/out.txt"; then
    ok "hook refuses ADS_AI_AUTHOR=$invalid"
  else bad "hook with ADS_AI_AUTHOR=$invalid"; fi
done

# ---- Usage errors exit 2 without committing.
repo="$(new_repo usage)" || bad "setup usage"
rc=0; in_repo "$repo" bash tools/commit-as-agent.sh claude || rc=$?
[ "$rc" -eq 2 ] && [ "$(commit_count "$repo")" -eq 0 ] && ok "helper exits 2 without a subject" || bad "missing subject (rc=$rc)"
rc=0; in_repo "$repo" bash tools/commit-as-agent.sh claude "" || rc=$?
[ "$rc" -eq 2 ] && [ "$(commit_count "$repo")" -eq 0 ] && ok "helper exits 2 with an empty subject" || bad "empty subject (rc=$rc)"

# ---- Preconditions: mode, enabled flag and hook installation.
repo="$(new_repo mode-executor)" || bad "setup mode-executor"
sed 's/^ai_attribution = .*/ai_attribution = "executor"/' "$base_cfg" > "$tmp/executor.toml"
if ! CFG="$tmp/executor.toml" in_repo "$repo" bash tools/commit-as-agent.sh claude "test(tools): add sample file" &&
   [ "$(commit_count "$repo")" -eq 0 ] && grep -q 'agent-author' "$tmp/out.txt"; then
  ok "helper requires ai_attribution = agent-author"
else bad "executor mode"; fi

repo="$(new_repo checks-off)" || bad "setup checks-off"
sed 's/^commits.enabled = .*/commits.enabled = false/' "$base_cfg" > "$tmp/off.toml"
if ! CFG="$tmp/off.toml" in_repo "$repo" bash tools/commit-as-agent.sh claude "test(tools): add sample file" &&
   [ "$(commit_count "$repo")" -eq 0 ]; then
  ok "helper refuses when commits.enabled = false"
else bad "checks disabled"; fi

repo="$(new_repo no-hook off)" || bad "setup no-hook"
if ! in_repo "$repo" bash tools/commit-as-agent.sh claude "test(tools): add sample file" &&
   [ "$(commit_count "$repo")" -eq 0 ] && grep -q 'core.hooksPath' "$tmp/out.txt"; then
  ok "helper refuses when the hook is not installed"
else bad "hook not installed"; fi

repo="$(new_repo bad-config)" || bad "setup bad-config"
sed 's/^commits.subject_max = .*/commits.subject_max = "invalid"/' "$base_cfg" > "$tmp/bad.toml"
if ! CFG="$tmp/bad.toml" in_repo "$repo" bash tools/commit-as-agent.sh claude "test(tools): add sample file" &&
   [ "$(commit_count "$repo")" -eq 0 ]; then
  ok "helper refuses an invalid configuration"
else bad "invalid configuration"; fi

# ---- A subject the checker rejects leaves no commit behind.
repo="$(new_repo bad-subject)" || bad "setup bad-subject"
if ! in_repo "$repo" bash tools/commit-as-agent.sh claude "Add sample file." &&
   [ "$(commit_count "$repo")" -eq 0 ]; then
  ok "helper creates no commit for a subject outside the pattern"
else bad "bad subject"; fi

echo
echo "Result: $passed passed, $failed failed."
[ "$failed" -eq 0 ]
