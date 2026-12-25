# TODO

## Cell sign-in is broken for now: Silicon Cells is off

Linking an interface to a Silicon Cell, so people can sign in through that Cell, does not work. It needs Silicon Cells,
which was switched off on purpose in December 2026. It was never turned on for Interfaces in production.

The public catalog and the Interfaces API do not run on Cells and are not affected.

This part stays broken until **Silicon Cloud**, the replacement for Silicon Cells, exists. It is not built yet.

When Silicon Cloud is ready:

- [ ] Move the link route, `POST /v1/interfaces/{id}/cells-link`, and the unlink route,
  `/v1/internal/cells/interfaces/{id}/unlink`, both in `crates/server/src/registry.rs`, to Silicon Cloud.
- [ ] Update the docs that describe Cells: `docs/cell-broker-contract.md`, `docs/implementation.md`,
  `docs/operations.md`, `deploy/README.md` and `understanding.md`.
- [ ] Test linking, sign-in and unlinking, then delete this section.
