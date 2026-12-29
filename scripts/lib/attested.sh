# shellcheck shell=bash
# Whether a file is what GitHub built for a release. Sourced, not run.
#
# At its end desktop-release.yml has GitHub sign a statement (an attestation) of the name and
# SHA-256 of each file its jobs reported. That proves the workflow, the commit, the branch and
# the run, and that these sums were reported there: nobody can make one for another commit or
# workflow, and a file swapped in the draft or in the run has none. It doesn't prove where a
# file was built, since only the last job asks for it: `--deny-self-hosted-runners` speaks of
# that job alone. So GitHub is asked for the machine of every job of the run as well.
release_repo=EliasHanken/yapp
release_workflow=.github/workflows/desktop-release.yml

# The command that checks `file` is of `commit` of main, into `attested_command`.
attested_command() { # file commit
    attested_command=(gh attestation verify "$1" --repo "$release_repo"
        --signer-workflow "$release_repo/$release_workflow" --signer-digest "$2"
        --source-ref refs/heads/main --source-digest "$2" --deny-self-hosted-runners)
}

# Whether the run `attested_run` of `file` is attested, under the name `name`: it's set here.
is_attested() { # file commit name
    local attested_command sha runs
    attested_run=''
    [[ $2 =~ ^[0-9a-f]{40}$ && $3 =~ ^[A-Za-z0-9._-]+$ ]] || return 1
    sha=$(shasum -a 256 "$1" | cut -d' ' -f1)
    [[ $sha =~ ^[0-9a-f]{64}$ ]] || return 1
    attested_command "$1" "$2"
    # The run is in the certificate, which GitHub fills in and a workflow can't.
    runs=$("${attested_command[@]}" --format json --jq "[.[].verificationResult
        | select(any(.statement.subject[]; .name == \"$3\" and .digest.sha256 == \"$sha\"))
        | .signature.certificate.runInvocationURI] | unique | .[]") || return 1
    [[ $runs =~ ^https://github\.com/$release_repo/actions/runs/([0-9]+)/attempts/[0-9]+$ ]] || {
        echo "no attestation, or more than one, names $3 with this SHA-256" >&2
        return 1; }
    # shellcheck disable=SC2034 # for whoever asked
    attested_run=${BASH_REMATCH[1]}
}

# Whether every job of the run, in each of its attempts, ran on a machine of GitHub's own, and
# all that a release needs succeeded: a `trial` leaves most of them out.
is_githubs_run() { # run
    local jobs name group group_id conclusion job
    [[ $1 =~ ^[0-9]+$ ]] || return 1
    jobs=$(gh api --paginate "repos/$release_repo/actions/runs/$1/jobs?filter=all&per_page=100" \
        --jq '.jobs[] | [.conclusion // "none", .runner_group_id // "none", .runner_group_name // "none", .name] | map(if . == "" then "none" else . end) | @tsv') \
        || return 1
    while IFS=$'\t' read -r conclusion group_id group name; do
        [ "$conclusion" != skipped ] || continue
        [ "$group_id" = 0 ] && [ "$group" = "GitHub Actions" ] || {
            echo "the job \"$name\" of run $1 ran on a machine of \"$group\", not on GitHub's" >&2
            return 1; }
    done <<<"$jobs"
    for job in "Draft the release" "Windows (x86_64)" "Linux (x86_64)" "macOS (Apple silicon, unsigned)" \
        "Attest every file"; do
        grep -qxF "success	0	GitHub Actions	$job" <<<"$jobs" || {
            echo "run $1 has no finished job \"$job\": a trial, or it failed" >&2
            return 1; }
    done
}
