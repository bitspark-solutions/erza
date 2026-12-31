# Scratch cleanup and ADR-0010 reconciliation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Remove scratch files (`output.txt`, `output2.txt`) from the repository, add minimal `.gitignore` entries, and update ADR-0010 to record the transcript endpoint and `session_in_profile` as shipped follow‑ups.

**Architecture:** The changes are purely administrative: file deletions, `.gitignore` edits, and a doc rewrite in ADR‑0010. No Rust core modifications are required; the daemon loopback bind and token checks stay unchanged. The `.gitignore` additions prevent accidental commits. The ADR‑0010 update records what was shipped in commit 32964b3, satisfying the “follow‑up work if product UI needs it” sentence.

**Tech Stack:** Rust workspace, Git, Markdown documentation, PowerShell for file ops.

**Spec:** `docs/superpowers/specs/2027-01-01-phase-13-ui-transcript-design.md` (covers the transcript design); the ADR‑0010 update follows the same reasoning that the transcript endpoint and `session_in_profile` are now shipped (commit 32964b3).

---
### Review Focus
- Ensure `.gitignore` additions do not exclude needed files.
- ADR‑0010 wording accurately reflects shipped transcript features.
- No Rust source files are modified.

---
### Task 1: Delete scratch files and add `.gitignore` entries
**Files:**
- Delete: `output.txt`
- Delete: `output2.txt`
- Modify: `.gitignore` (add `output.txt` and `output2.txt`)

**Interfaces:**
- Consumes: none
- Produces: clean repo root without the two scratch files

**Steps:**
- [ ] **Step 1:** Remove `output.txt` from the working tree.
- [ ] **Step 2:** Remove `output2.txt` from the working tree.
- [ ] **Step 3:** Edit `.gitignore` to append `output.txt` and `output2.txt`.
- [ ] **Step 4:** Run `git status` to confirm the files are gone and the ignore entries are present.

---
### Task 2: Update ADR‑0010 to record shipped transcript follow‑ups
**Files:**
- Modify: `docs/decisions/0010-rust-ui-framework.md` (ADR‑0010)

**Interfaces:**
- Consumes: current ADR‑0010 text (lines 71‑74)
- Produces: updated ADR‑0010 with the transcript endpoint and `session_in_profile` noted as shipped

**Steps:**
- [ ] **Step 1:** Edit the ADR‑0010 paragraph (lines 71‑74) to mention `GET /sessions/{id}/messages` and `session_in_profile(profile_id, session_id)` as shipped (commit 32964b3).

---
**Completion criteria:** All steps checked; `git status` clean (no untracked scratch files); `.gitignore` contains the two entries; ADR‑0010 reflects shipped transcript features.
