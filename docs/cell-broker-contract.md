# Interface Cell broker candidate

This is an unshipped contract. Normal Cell linking requires both a current
Interface creator bearer and the separately administered
`INTERFACES_CELLS_LINK_TOKEN`, supplied by Cells as
`X-Cells-Service-Authorization: Bearer …`. A missing or shorter-than-32-byte
secret disables linking. Provision the same high-entropy secret to Cells under
`CELLS_INTERFACES_LINK_TOKEN`; do not put it in source, logs or browser code.

Selection generations never move backwards. The service-only unlink endpoint
requires the exact former Cell and callback and an immediately succeeding
tombstone generation. It retains the inactive tombstone even when unlink
arrives before the initial link, and returns `superseded` only when a strictly
newer binding has committed. Uncertain remote results remain pending and use
the same idempotency key on retry.

Accounts, Interfaces and Cells need a coordinated migration and independently
reviewed deployment. Verify real cross-service concurrent selection, unlink,
outage and recovery behavior before activation. A check is point-in-time; it
cannot recall a token returned before a subsequent revocation.
