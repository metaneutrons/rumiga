# Review of the machine requirements

Use this list to review the [specification](../spec.md) before approving a
milestone. A check records that the criterion is precise and testable.
Implementation and qualification have separate evidence.

- [ ] CHK001 · FR-001–002. Can a reviewer predict admission or a specific failure for an absent device, a missing build capability and an electrically incompatible pairing?
- [ ] CHK002 · FR-002–003. Is the owner of dirty media explicit on each success, cancellation and persistence failure, including when two boards cannot coexist?
- [ ] CHK003 · FR-003–004. Can two implementations identify the same first unprocessed event after suspension, including CPU STOP and a future DMA beat?
- [ ] CHK004 · FR-004. Is every dependency needed for continuation represented in the state or identified as required immutable input?
- [ ] CHK005 · FR-005–006. For each enabled revision, does the source establish enough timing precision to distinguish two contenders and the edge at which data becomes visible?
- [ ] CHK006 · FR-006. Can a missing CPU edge be distinguished from an incorrect board wait without relying on a game's final image?
- [ ] CHK007 · FR-007. Does the case declare its observation horizon, strict streams, independent holdout, external stimuli and any supplied internal events before tuning?
- [ ] CHK008 · FR-007. Can the reviewer distinguish a reference disagreement from an instrumentation change, missing observation or incomplete run?
- [ ] CHK009 · FR-008. Does the selected target have a specified storage budget and an observable outcome when that budget is exhausted?
