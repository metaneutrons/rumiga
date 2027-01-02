# Exploratory observations

Some measurements cover machine profiles, peripherals or workloads that
the public board cannot run yet. The register keeps their measured values
as research questions. For those rows the baseline identifies the
publication of this protocol. The original implementation, private traces
and media are not prerequisites for the public tests. These observations
cannot establish a regression or a pass on the current board.

## Workloads

Use the [cold cases](README.md) to reconstruct the configuration, media
identity, action times and limits. Compare each reference separately from
reset, retain the first unequal CPU start and match the DMA strobe before
comparing transferred words. Record raster parity with the displayed frame
at a save boundary. Validate audio on the input word, reload, sample and
interrupt streams separately. An empty or silent capture needs a positive
control. Record the first pixel difference before testing an alternative
crop or a different palette strobe.

## Processor and chipset probes

Use the [bus contract](../../../specs/001-machine/contracts/bus.md) to
isolate fetch, execution and operand transfers. Separate aligned and split
accesses, cold and warm caches, and observation windows with or without
DMA contention. For exception frames compare each offset, the stacked
status register and the result of a restart. Masking internal words needs
independent evidence. For an accelerator, preserve the fractional conversion
between the processor and board clocks over save and restore.

## Requalification

A field number or a terminal screenshot alone cannot reproduce a run.
Start by recovering the missing observable described in the record.
When the configuration becomes available, add an independent, runnable
[case](../../../specs/001-machine/verification.md) and a linked board
finding before drawing conclusions about the implementation.
