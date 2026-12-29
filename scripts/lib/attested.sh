# shellcheck shell=bash
# Whether a file is what GitHub built for a release. Sourced, not run.
#
# desktop-release.yml has GitHub sign a statement of each file's SHA-256, the workflow, the
# branch and the commit (an attestation). Nobody can make one for another commit, or for
# another workflow, and a file swapped in the draft or in the run has none.
release_repo=EliasHanken/yapp
release_workflow=.github/workflows/desktop-release.yml

# The command that checks `file` was built from `commit` of main, into `attested_command`.
attested_command() { # file commit
    attested_command=(gh attestation verify "$1" --repo "$release_repo"
        --signer-workflow "$release_repo/$release_workflow" --signer-digest "$2"
        --source-ref refs/heads/main --source-digest "$2" --deny-self-hosted-runners)
}

is_attested() { # file commit
    local attested_command
    [[ $2 =~ ^[0-9a-f]{40}$ ]] || return 1
    attested_command "$1" "$2"
    "${attested_command[@]}" >/dev/null
}
