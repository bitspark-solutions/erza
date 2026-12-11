# ADR-0005: Permission model — Read/Write levels, workspace jail, secret-file denial

Status: Accepted (Milestone 1)

## Context

Tools are the agent's hands. Spec §7.3/§7.9 require least privilege from day one: canonicalized workspace paths, traversal/symlink denial, write gating, approval for destructive ops. A full approval UX is Phase 7; Milestone 1 needs a model that is safe by default yet testable.

## Decision

Two ordered permission levels (`Read`, `Write`). Context carries one boolean (`allow_write_tools`, default false): when false, write tools are neither advertised to the model nor dispatchable. All paths are jailed to the canonical workspace root; secret-bearing filenames are denied outright. Interactive approvals and the shell tool's process controls layer onto this model in Phase 7 without changing tool signatures.
