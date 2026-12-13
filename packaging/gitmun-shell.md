# Packaging Gitmun Shell

Ordinary builds do not require the companion checkout. Windows release jobs
without a pin build the standard Gitmun packages and report that shell integration
is absent. To enable the integration for a release:

1. Test and publish the corresponding cst8t/gitmun-shell revision. Store its full
   40-character commit ID on one line in `packaging/gitmun-shell.rev` in Gitmun.
2. While that repository is private, configure the Gitmun Actions secret
   `GITMUN_SHELL_READ_TOKEN` with read access to that repository's contents only.
   Keep access credentials out of both checkouts. A malformed or inaccessible pin
   fails the build.
3. Build the Windows bundles. The classic installer job downloads checksum-pinned
   Tauri templates and extends Gitmun's existing installer configuration. The
   MSIX job builds the DLL from source and adds both directory registrations.
4. Test the signed MSIX, NSIS and MSI on Windows 10 and 11. Check folder and
   background actions, silent opt-out, upgrade, repair and removal. Verify the
   previous integration choice survives automatic updates. Check WinGet with
   both installer types. Keep the shell and application revisions paired when
   rolling back.

For local testing from the Gitmun root with a sibling shell checkout, run
`python ../gitmun-shell/windows/prepare.py src-tauri/target/shell`.
Append `--config src-tauri/target/shell/shell.json` to the Tauri bundle arguments
for NSIS and MSI. For MSIX use `packaging/msix/add-shell.ps1` on a freshly staged
layout before packaging, passing `-Layout` and the built DLL path via `-Dll`.

The Linux archive is a separate download. Private repository releases are
accessible only to authorised users. No Linux desktop integration is installed
by the Gitmun application.
