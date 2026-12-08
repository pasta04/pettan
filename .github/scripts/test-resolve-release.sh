#!/usr/bin/env bash
# Tests resolve-release.sh with a stand-in `gh` (branches main and feature/x, existing tag v0.0.9).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
stub="$(mktemp -d)"
trap 'rm -rf "$stub"' EXIT
cat >"$stub/gh" <<'STUB'
#!/usr/bin/env bash
case "$2" in
  repos/o/r/git/ref/heads/main) echo aaa111 ;;
  repos/o/r/git/ref/heads/feature/x) echo bbb222 ;;
  repos/o/r/git/ref/tags/v0.0.9) exit 0 ;;
  *) exit 1 ;;
esac
STUB
chmod +x "$stub/gh"

failures=0
# expect <ok|error> <expected output fragment> <env assignments...>
expect() {
  local want="$1" fragment="$2" out status=0
  shift 2
  out=$(env -i PATH="$stub:$PATH" REPO=o/r GITHUB_OUTPUT=/dev/stdout "$@" "$here/resolve-release.sh" 2>&1) || status=$?
  if { [[ $want == ok && $status -ne 0 ]] || [[ $want == error && $status -eq 0 ]]; } || [[ "$out" != *"$fragment"* ]]; then
    echo "FAIL [$*]: wanted $want with '$fragment', got status $status: $out"
    failures=$((failures + 1))
  fi
}

expect ok "sha=aaa111" EVENT=workflow_dispatch INPUT_VERSION=0.1.0 INPUT_REF=main
expect ok "tag=v0.1.0" EVENT=workflow_dispatch INPUT_VERSION=0.1.0 INPUT_REF=main
expect ok "tag=v0.2.0-rc.1" EVENT=workflow_dispatch "INPUT_VERSION= 0.2.0-rc.1 " INPUT_REF=feature/x
expect ok "sha=bbb222" EVENT=workflow_dispatch INPUT_VERSION=1.0.0-alpha.0.x-y INPUT_REF=feature/x
expect error "v を付けない" EVENT=workflow_dispatch INPUT_VERSION=v0.1.0 INPUT_REF=main
expect error "semver ではありません" EVENT=workflow_dispatch INPUT_VERSION=0.1 INPUT_REF=main
expect error "semver ではありません" EVENT=workflow_dispatch INPUT_VERSION=01.0.0 INPUT_REF=main
expect error "semver ではありません" EVENT=workflow_dispatch INPUT_VERSION=1.0.0-01 INPUT_REF=main
expect error "semver ではありません" EVENT=workflow_dispatch INPUT_VERSION=1.0.0+build INPUT_REF=main
expect error "semver ではありません" EVENT=workflow_dispatch "INPUT_VERSION=0.1.0;rm -rf" INPUT_REF=main
expect error "すでにあります" EVENT=workflow_dispatch INPUT_VERSION=0.0.9 INPUT_REF=main
expect error "見つかりません" EVENT=workflow_dispatch INPUT_VERSION=0.1.0 INPUT_REF=nope
expect error "ブランチを指定" EVENT=workflow_dispatch INPUT_VERSION=0.1.0 INPUT_REF=
expect ok "sha=ccc333" EVENT=push PUSHED_TAG=v0.1.0 PUSHED_SHA=ccc333
expect error "v で始まって" EVENT=push PUSHED_TAG=0.1.0 PUSHED_SHA=ccc333
expect error "semver ではありません" EVENT=push PUSHED_TAG=v0.1 PUSHED_SHA=ccc333

if ((failures)); then
  echo "$failures failure(s)"
  exit 1
fi
echo "resolve-release: all cases passed"
