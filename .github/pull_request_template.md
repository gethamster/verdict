## What should change?

Describe the expected behavior and what would disprove it. Link an issue if there is one.

## Contract and ownership

- Contract path and version, or the existing requirement that covers this change
- Contract author
- Implementer
- Link to the approved contract version and the freeze record from before implementation

The contract author and implementer must be different people or agents. Give both names or separate agent session IDs. Ask the author to revise the contract if the intended behavior changes.

## Evidence

- [ ] The author ran `verdict freeze --contract FILE` before implementation.
- [ ] A reviewer ran `verdict run --contract FILE --no-reuse` on the candidate.
- [ ] I listed the checks I could not run and any changed or removed protections.

Give the failing example, the result after the fix, the tested revision and the exit codes. Remove secrets and private paths. See [Contributing](https://github.com/gethamster/verdict/blob/main/CONTRIBUTING.md) for the full project check.
