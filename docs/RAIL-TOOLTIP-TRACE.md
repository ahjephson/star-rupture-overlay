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
| Unresolved | One | Show the item with **Expects**. |
| One | Unresolved | Show the item with **Provides**. |
| One | One, same item | Show the item with the source label. |
| One | One, different item | Indeterminate. |
| None | Multiple | Indeterminate. |
| Multiple | None | Indeterminate. |

When both sides are configured, use **Factory**, **Dispatcher** or **Storage** where the sources establish that label for the item shown. Use **Rail supply** when the source type is uncertain. Use the disconnected wording when a completed trace finds no endpoint on that side. Preserve validated items when an endpoint is unset, a recipe is missing from the catalogue, or the other direction cannot be resolved. An Orbital Cargo Launcher can remain a confirmed destination even when its selected recipe has no authored asset reference. Show **Indeterminate** when the known items conflict under the rules above.

Single-rail Supports pass the trace through to the connected socket. Multirail traces follow the paired lane.

The optional **Show source and destination names** setting expands the tooltip when the trace identifies a building at either end. Buildings without a custom name use their standard building name in italics. The standard tooltip shows the source type and item.

## Live inspection

Inspect one rail point at a time. Record the targeted segment, the forward and backward paths, each modulator branch and its configured endpoint, and the tooltip actually shown. Identify the first hop where either direction stops or reports a different result.
