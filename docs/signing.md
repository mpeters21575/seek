# Code signing (Authenticode)

> **Status (Dec 2026):** the SignPath Foundation application was turned down for now (not enough
> public visibility yet). Releases are built unsigned until `SIGNPATH_API_TOKEN` is set, through a
> later Foundation approval or a paid SignPath subscription.

Releases can be signed by [SignPath Foundation](https://signpath.org), free for open-source
projects. The Foundation wants a *Code signing policy* section in the README (taken out while
releases are unsigned; see git history). The release workflow
signs only when the `SIGNPATH_API_TOKEN` secret is set; without it releases are unsigned.

## One-time setup

1. Apply at <https://signpath.org/apply>. Conditions: <https://signpath.org/terms>. Turn on
   multi-factor sign-in for GitHub and SignPath.
2. Once accepted, in SignPath:
   - add the trusted build system *GitHub.com* and link it to the project;
   - create the signing policy `release-signing` (manual approval);
   - create the two artifact configurations below.
3. In GitHub, *Settings → Secrets and variables → Actions*:
   - secret `SIGNPATH_API_TOKEN`: API token of a SignPath user with the submitter role;
   - variables `SIGNPATH_ORGANIZATION_ID` and `SIGNPATH_PROJECT_SLUG`.

The release workflow then sends two signing requests per tag: `Seek.exe`, then the installer
built around the signed `Seek.exe`. Approve both on signpath.io; each waits up to four hours.
The update signature (`Seek.exe.minisig`) is made afterwards, so it covers the signed file.

## Artifact configurations

Slug `seek-exe`:

```xml
<artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
  <pe-file path="Seek.exe" product-name="Seek">
    <authenticode-sign/>
  </pe-file>
</artifact-configuration>
```

Slug `installer`:

```xml
<artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
  <pe-file path="Seek_*_x64-setup.exe" product-name="Seek">
    <authenticode-sign/>
  </pe-file>
</artifact-configuration>
```
