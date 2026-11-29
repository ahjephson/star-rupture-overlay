# Rail tooltip trace rules

The rail tooltip compares configured item types along the supply path in both directions.

1. Start at the targeted rail and walk forward to the final destination. At a Rail Modulator, follow each reachable outgoing branch to its destination. Record the configured item types. If all configured destinations agree, record one destination item type.
2. Walk backward from the targeted rail to the source. At a Rail Modulator, follow each reachable incoming branch to its source. Record the configured item types. Count distinct types across branches, so several endpoints configured for the same item agree on one type.
3. Resolve the result using the two sets of item types.

| Source item types | Destination item types | Tooltip result |
| --- | --- | --- |
| Multiple | Multiple | Indeterminate. |
| One | Multiple | Show the source item. |
| Multiple | One | Show the destination item. |
| None | One | Show the item with **Expects (not connected)**. |
| One | None | Show the item with **Provides (not connected)**. |
| One | One, same item | Show the item with the source label. |
| One | One, different item | Indeterminate. |
| None | Multiple | Indeterminate. |
| Multiple | None | Indeterminate. |

When both sides are configured, use **Factory**, **Dispatcher** or **Storage** where the sources establish that label for the item shown. Use **Rail supply** when the source type is uncertain. An endpoint with no configured item and a trace that could not reach or validate an endpoint are separate observations.

Single-rail Supports pass the trace through to the connected socket. Multirail traces follow the paired lane.

## Live inspection

Inspect one rail point at a time. Record the targeted segment, the forward and backward paths, each modulator branch and its configured endpoint, and the tooltip actually shown. Identify the first hop where either direction stops or reports a different result.
