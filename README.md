# oss-verdict

The Supabuild evals service: **Record**, **Measure**, **Check**. This is the M1 scaffold. It reads raw OTel from ClickHouse and keeps its own tables in Postgres. See [AGENTS.md](AGENTS.md), [docs/architecture.md](docs/architecture.md) and [docs/open-questions.md](docs/open-questions.md).

```sh
cargo test                                   # pure and in-memory tests
scripts/verify-contract.sh                   # frozen contract hashes (D-022)
docker compose -f deploy/local/docker-compose.yml up -d
```

Private under gethamster (D-032). **License: OPEN**, not chosen yet, so there is no LICENSE file.

Renaming: `scripts/rename.sh <new-name>` and `scripts/test-rename.sh`. The current name is in `.service-name`.

History: planned as `oss-evals` (see supabuild-docs `oss-evals-spec.md` and `oss-evals-m1-plan.md`). <!-- rename:keep -->
