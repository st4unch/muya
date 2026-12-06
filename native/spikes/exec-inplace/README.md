# In-place exec spikes (unsigned, not under launchd) behind PRD `docs/prd-update-keeps-sessions.md` §10 / D20 / AC9.

Run: `bash run.sh` (builds both into a temp dir and runs `execve-pty` once and `setexec-inherit` with 0 and 6 extra threads).
