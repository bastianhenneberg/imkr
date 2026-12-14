#!/usr/bin/env bash
# Rerun the failed jobs of a workflow run when GitHub never gave them a runner.
#
#   rerun-unacquired.sh RUN_ID ATTEMPT [--dry-run]
#
# GitHub's macOS arm64 runners are sometimes short: the job queues, GitHub asks
# for a runner every five minutes, and after fifteen it cancels the job with the
# annotation below, without a runner name or a single step. A rerun a little
# later gets one. This reruns only then: every failed job of the attempt has to
# carry that annotation, so a job that failed on its own keeps the run red.
# At most up to the third attempt, so a long shortage still ends. ATTEMPT is the
# attempt that finished (the workflow_run event names it); if the run has moved
# on to a newer one meanwhile, someone reran it already and this does nothing.
# --dry-run only says what it would do, also for an earlier attempt.
#
# Needs gh with a token that may read checks and write actions. GH_REPO names
# the repository; in the workflow it is always the workflow's own.
set -euo pipefail

usage='usage: rerun-unacquired.sh RUN_ID ATTEMPT [--dry-run]'
run=${1:?$usage}
attempt=${2:?$usage}
dry_run=${3:-}
max_attempts=3
unacquired='The job was not acquired by Runner of type hosted even after multiple attempts'

latest=$(gh api "repos/{owner}/{repo}/actions/runs/$run" --jq .run_attempt)
if [ "$dry_run" != --dry-run ] && [ "$latest" != "$attempt" ]; then
  echo "run $run: attempt $attempt is no longer the latest ($latest), no rerun"
  exit 0
fi
if [ "$attempt" -ge "$max_attempts" ]; then
  echo "run $run: attempt $attempt of $max_attempts, no more reruns"
  exit 0
fi

# The jobs of this attempt that did not succeed, one "id<TAB>name" per line.
failed=$(gh api "repos/{owner}/{repo}/actions/runs/$run/attempts/$attempt/jobs?per_page=100" \
  --jq '.jobs[] | select(.conclusion != null and .conclusion != "success" and .conclusion != "skipped" and .conclusion != "neutral") | [.id, .name] | @tsv')
if [ -z "$failed" ]; then
  echo "run $run: attempt $attempt has no failed job"
  exit 0
fi

while IFS=$'\t' read -r id name; do
  # A job's annotations hang on its check run, which has the job's id. Read
  # them whole before searching: grep -q in a pipe stops reading at the first
  # match, gh dies of SIGPIPE, and with pipefail a match would count as none.
  messages=$(gh api "repos/{owner}/{repo}/check-runs/$id/annotations" \
    --jq '.[] | select(.annotation_level == "failure") | .message')
  if grep -qxF "$unacquired" <<< "$messages"; then
    echo "run $run: $name never got a runner"
  else
    echo "run $run: $name failed for another reason, no rerun"
    exit 0
  fi
done <<< "$failed"

if [ "$dry_run" = --dry-run ]; then
  echo "run $run: would rerun the failed jobs (attempt $((attempt + 1)))"
else
  gh run rerun "$run" --failed
  echo "run $run: reran the failed jobs (attempt $((attempt + 1)))"
fi
