---
"@plaguefps/img": patch
---

Fix converted and archived images being readable only by the user who ran `img`. New outputs now follow your umask (usually `644`), `--overwrite` keeps the replaced file's permissions, and `--move` keeps the original's permissions.
