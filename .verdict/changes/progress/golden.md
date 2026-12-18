## oss-verdict: ACCEPT

| | |
|---|---|
| Contract | `local/p/main v1` |
| Artifact | `sha256:5c95269cda2e761a55577059c29f7c45f0504aa4afc266ed0aa0714597e5e6f9` (manifest) |
| Environment | `progress-golden` |
| Evaluator | `oss-verdict-evaluator-1` |
| Verdict | #1 |

| Obligation | Mandatory | State | Evidence |
|---|---|---|---|
| `o1-slow`: slow-pass passes | yes | supported | #1 `slow-pass` pass (exit 0, <ms> ms) |
| `o2-fast-fail`: fast-fail passes | no | contradicted | #2 `fast-fail` fail (exit 3, <ms> ms) |
| `o3-mid`: mid-pass passes | yes | supported | #3 `mid-pass` pass (exit 0, <ms> ms) |
| `o4-slow-again`: slow-pass passes, seen by a second obligation | yes | supported | #4 `slow-pass` pass (exit 0, <ms> ms) |
| `o5-no-expect`: no-expect prints what it should | no | contradicted | #5 `no-expect` fail (exit 0, <ms> ms, expected output missing) |
