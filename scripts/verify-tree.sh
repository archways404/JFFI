#!/bin/sh
# JFFI local checks v2
# Installed inside the Git directory. Never execute code from a branch just fetched.
set -eu

release_branch() {
    case "$1" in refs/heads/main|refs/heads/master) return 0 ;; *) return 1 ;; esac
}

syncing_upstream() {
    # A fast-forward to the same remote branch brings in an existing release
    # history. Never treat a pull from a topic branch as synchronization.
    branch=$(git symbolic-ref --short -q HEAD) || return 1
    upstream=$(git rev-parse --symbolic-full-name '@{upstream}' 2>/dev/null) || return 1
    case "$upstream" in refs/remotes/*/"$branch") ;; *) return 1 ;; esac
    incoming=$(awk -F '\t' '$2 == "" {print $1}' "$(git rev-parse --git-path FETCH_HEAD)") || return 1
    test "$incoming" = "$(git rev-parse --verify "$upstream")" &&
        git merge-base --is-ancestor HEAD "$incoming"
}

require_result() {
    file="$(git rev-parse --git-common-dir)/jffi-passed-tree"
    if ! { test -f "$file" && read -r passed < "$file" && test "$passed" = "$1"; }; then
        echo "JFFI needs passing local tests for this exact file tree." >&2
        echo "Stage the changes and run python jffi.py check in the checkout to be pushed." >&2
        exit 1
    fi
}

use_template() {
    echo "Use python jffi.py merge <branch> to choose the version and release, then test locally." >&2
    echo "For a pending merge, stage resolutions and run python jffi.py merge --continue." >&2
    exit 1
}

case "${0##*/}" in
    pre-push)
        while read -r local_ref oid remote_ref remote_oid; do
            release_branch "$remote_ref" || continue
            case "$oid" in *[!0]*) ;; *) continue ;; esac
            tree=$(git rev-parse --verify "$oid^{tree}")
            require_result "$tree"
        done
        ;;
    pre-commit|pre-merge-commit)
        if test "${0##*/}" = pre-commit && ! test -f "$(git rev-parse --git-path MERGE_HEAD)" &&
            ! test -f "$(git rev-parse --git-path SQUASH_MSG)"; then
            exit 0
        fi
        release_branch "$(git symbolic-ref -q HEAD || :)" || exit 0
        if test "${JFFI_MERGE_PHASE-}" != commit; then
            use_template
        fi
        tree=$(git write-tree)
        require_result "$tree"
        ;;
    reference-transaction)
        test "$1" = prepared || exit 0
        while read -r old new ref; do
            case "$ref" in
                ORIG_HEAD)
                    # Fast forwards never run pre-merge-commit. Reject a plain merge
                    # before Git changes the index or checks out the incoming files.
                    case "${GIT_REFLOG_ACTION-}" in
                        merge|'merge '*)
                            if release_branch "$(git symbolic-ref -q HEAD || :)" &&
                                test "${JFFI_MERGE_PHASE-}" != prepare; then
                                use_template
                            fi
                            ;;
                        pull|'pull '*)
                            if release_branch "$(git symbolic-ref -q HEAD || :)"; then
                                syncing_upstream || use_template
                            fi
                            ;;
                    esac
                    ;;
                refs/heads/*)
                    release_branch "$ref" || continue
                    test "$old" != "$new" || continue
                    case "$new" in *[!0]*) ;; *) continue ;; esac
                    case "${GIT_REFLOG_ACTION-}" in
                        merge|'merge '*) ;;
                        pull|'pull '*)
                            if syncing_upstream && test "$new" = "$incoming"; then
                                continue
                            fi
                            ;;
                        *) test -f "$(git rev-parse --git-path MERGE_HEAD)" ||
                           test -f "$(git rev-parse --git-path SQUASH_MSG)" || continue ;;
                    esac
                    tree=$(git rev-parse --verify "$new^{tree}")
                    require_result "$tree"
                    ;;
            esac
        done
        ;;
esac
