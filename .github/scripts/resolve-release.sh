#!/usr/bin/env bash
# Decides the release tag and commit for .github/workflows/release.yml (spec 07 §6).
#
# Input (environment):
#   EVENT          push | workflow_dispatch
#   PUSHED_TAG     tag name of a push (vX.Y.Z[-pre])
#   PUSHED_SHA     commit of the pushed tag
#   INPUT_VERSION  manual run: version without "v"
#   INPUT_REF      manual run: branch name
#   REPO           owner/name, GH_TOKEN for `gh api`
# Output: tag=... and sha=... appended to $GITHUB_OUTPUT (stdout when unset).
set -euo pipefail

fail() {
  echo "::error::$1" >&2
  exit 1
}

# Semantic Versioning 2.0.0 without build metadata ("+..." is not usable in a tag name
# that tools agree on, and check-version.ps1 compares X.Y.Z only).
semver='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-((0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)(\.(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*))?$'

check_version() {
  [[ "$1" =~ $semver ]] ||
    fail "版 '$1' は semver ではありません。X.Y.Z か X.Y.Z-プレリリース(例: 0.2.0-rc.1)で、v は付けずに指定してください。"
}

case "${EVENT:-}" in
  push)
    tag="${PUSHED_TAG:?}"
    [[ "$tag" == v* ]] || fail "タグ '$tag' は v で始まっていません。"
    check_version "${tag#v}"
    sha="${PUSHED_SHA:?}"
    ;;
  workflow_dispatch)
    version="${INPUT_VERSION:-}"
    version="${version#"${version%%[![:space:]]*}"}" # trim leading spaces
    version="${version%"${version##*[![:space:]]}"}" # trim trailing spaces
    [[ "$version" != v* ]] || fail "版には v を付けないでください(例: 0.1.0)。"
    check_version "$version"
    tag="v$version"
    ref="${INPUT_REF:-}"
    [[ -n "$ref" ]] || fail "ブランチを指定してください。"
    if ! sha=$(gh api "repos/$REPO/git/ref/heads/$ref" --jq .object.sha 2>/dev/null); then
      fail "ブランチ '$ref' が見つかりません。名前を確かめてください(refs/heads/ は付けない)。"
    fi
    if gh api "repos/$REPO/git/ref/tags/$tag" --silent 2>/dev/null; then
      fail "タグ $tag はすでにあります。別の版を指定してください。"
    fi
    echo "ブランチ $ref の $sha を $tag としてリリースします。"
    ;;
  *)
    fail "想定していないイベントです: ${EVENT:-(なし)}"
    ;;
esac

{
  echo "tag=$tag"
  echo "sha=$sha"
} >>"${GITHUB_OUTPUT:-/dev/stdout}"
