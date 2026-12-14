Draft notes for the next release. One line per merged change; turned into `vX.Y.Z.md` at release time.

**New**
- **Git repositories.** Every repository shows as one result (type `.git`), under the repository's name. The preview shows branch, remote and the latest activity; Space opens a commit graph. Seek never indexes what is inside `.git`, and this can no longer be switched off by removing a skip rule. The first start after this update does one full scan.
- Signed with a SignPath Foundation certificate: no more *Unknown publisher*. [Code signing policy](https://github.com/mpeters21575/seek#code-signing-policy).
- **Words as pills.** Each word you type becomes a pill in the search box. Switch it between *Contains* and *Exclude*, or remove it with ×; Backspace takes the last one back to edit. `-backup` leaves out everything with "backup" in its name or folder.
- **Regular expressions.** `/^IMG_\d+\.jpg$/` matches names by pattern (Settings → Behavior, on by default).
- Settings: index numbers at a glance, hotkey presets in a grid, and a note that the look preview is only an example.
- **New installs on Windows search the whole system drive.** The default location is `C:\` instead of your user folder, so folders such as `C:\Projects` are found. `C:\Windows` and both `Program Files` folders are left out (remove them under *Always skip* if you want them). Existing installs keep their locations.
- **Icons follow your accent colour.** File, folder and app icons use the accent instead of a colour per file type; in the light theme a darker shade of it, so they stay readable.
- **Documents preview as a page.** PDF, Word and RTF files show in the preview as a sheet of paper instead of a block of code-style text. A PDF shows its real first page when Windows can supply one.
