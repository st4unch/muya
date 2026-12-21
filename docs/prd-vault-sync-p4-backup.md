# Vault sync P4 backup

Scheduled one-way backup of the notes vault to folders or an external disk. Full plan: `docs/prd-vault-sync.plan-p4.md`. Design: `docs/prd-vault-sync.md` §6.6.

| Task | What |
|---|---|
| 1 | Research: macOS disk-access prompt for the daemon, fsync and rename on exFAT |
| 2 | Mirror engine in `muya-core` (copy, keep replaced files under `versions/`, marker, refusals) |
| 3 | Schedule and RPCs in `muyad` (`backup_targets`, `set_backup_target`, `backup_now`) |
| 4 | BACKUP section in the Notes vault sync sheet |
| 5 | Live verification rows B1-B6 and the record |

Open question (blocks Task 4): whether `muyad` can get "Removable Volumes" access; Task 1 answers it.

Status: plan written, waiting for the operator's go-ahead.
