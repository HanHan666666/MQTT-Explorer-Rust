# Documentation

1. Read [SPEC.md](SPEC.md) for scope, boundaries, architecture, resource policies and acceptance.
2. Read [TASKS.md](TASKS.md) for the current phased checklist and gates.
3. Read all [architecture decision records](ADR/) before implementation. Proposed means the choice is not yet validated or accepted.
4. Place reproducible benchmark methods and results in docs/benchmarks as they are created.
5. See the [classic issue audit](validation/2026-11-25-upstream-issue-audit.md) and its linked matrix for parity regressions and release checks.
6. Use the [local verification plan](validation/local-verification-plan.md) for outstanding checks that can run on Windows or with disposable Docker brokers.
7. See [External Comparison](external-comparison.md) for tool discovery and how to contribute another launcher.
8. See [Agent Integration](agent-integration.md) for the CLI, MCP, local transport, permissions, and query contracts.
9. Use the [source map](source-map.md) to find the owner of a desktop or core change and its regression tests.

The Chinese source specification in the repository is the initial baseline. Once the Phase -1 documents are committed, SPEC, TASKS and the ADRs are the direct implementation authority. Update SPEC and the relevant ADR together when architecture changes, maintain task status with evidence, and synchronize the original design record to prevent divergence. Record measured results separately from targets. Keep documentation in English. Phase -1 must be committed before Phase 0 code, and Phase 0 must validate the three-platform and protocol/storage gates before large-scale implementation.
