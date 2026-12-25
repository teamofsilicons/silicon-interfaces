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

A service-authenticated unlink can reconcile only an exact pending Cell-link
for the same Cell, callback and generation. A strictly newer service-authenticated
selection can likewise reconcile an older pending Cell-link. Accounts confirms
the exact committed sync or durably cancels its original request before the
registry clears the pending operation; cancelled retries stay rejected. Other
pending Interface changes still require their ordinary recovery path. Network
uncertainty leaves the operation pending rather than assuming a result.

Accounts, Interfaces and Cells need a coordinated migration and independently
reviewed deployment. Verify real cross-service concurrent selection, unlink,
outage and recovery behavior before activation. A check is point-in-time; it
cannot recall a token returned before a subsequent revocation.
