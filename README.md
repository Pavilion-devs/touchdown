# Touchdown

Moves a live Linux server into [Virtax](https://virtax.dev) while it keeps working.

Being built for the Virtax holiday hackathon, 27 December 2026 to 2 January 2027. Nothing here is ready to use yet.

- `prototype/copy`: copies a disk exactly while a program keeps writing to it, using eBPF to track changed blocks
- `prototype/boot`: starts a BIOS-only server's disk under UEFI, from a separate boot disk
