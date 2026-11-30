# Retro: implement-spec #36, first wave

On 2026-11-30 a retro read the transcripts of the #43 (150 tool calls, 50 min) and #40 (39 min) implementers, the two with most friction.

- About 30 of #43's minutes went to chasing the moving integration branch and waiting on CI.
- The known-red comment-lint on the integration branch cost each agent 3–5 calls to rule out. Action taken: the brief now says to ignore those three findings.
- Brief rules 4 and 6 conflicted (close the CI PR when green, then merge the base again), so PRs were closed and reopened and one head never ran CI. Action taken: rule 6 now merges the base once, waits for CI on that exact SHA, then closes.
- Hand-written CI wait loops hit the 600 s tool timeout; a macOS job waited 15 min for a runner unnoticed. Action taken: a `ci-wait.sh` lever was commissioned.
- Verification one-liners were retyped about 7 times and the Windows target drifted. Action taken: a `verify.sh` lever was commissioned.
- Two concurrent `reflink-test.sh` runs failed on `losetup`. Action taken: a flock-and-retry fix was commissioned.
- Locating the `add` phases took about 7 minutes. Queued: a phase map in this wiki.
