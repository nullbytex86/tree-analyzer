# Security policy

## Data handling

Tree Analyzer runs locally. It sends **no telemetry**. Its only network access is one anonymous request to GitHub for the latest release at startup (disable with Settings `U`); updates are downloaded only after you confirm and are SHA-256 verified. The local SQLite index contains scanned paths and metadata; protect it like any other information about your files.

## Cleanup behaviour

- Recommendations are not actions. Items are unchecked by default.
- Only SAFE / LOW RISK items can be applied, after a separate explicit confirmation.
- Applying moves items to the operating system trash. Errors are surfaced; there is **no permanent-deletion fallback**.
- System-protected paths, symbolic links, reparse points, changed files, hard-linked cleanup candidates and REVIEW / PROTECTED recommendations are refused.
- Identity, size, modification time and link count are re-validated immediately before the trash call. This narrows but cannot eliminate path-substitution races against another local process that can modify the same directories.

Do not treat this application as a privilege boundary, and do not run it elevated for routine use.

## Supported versions

Only the latest release receives security fixes.

## Reporting a vulnerability

Please use GitHub's private vulnerability reporting: <https://github.com/nullbytex86/tree-analyzer/security/advisories/new>. Include the affected version, platform, reproduction steps and impact. Do **not** attach personal scan databases or file listings. You can expect an acknowledgement within a few days.

## Verification scope

CI builds and tests on Windows and Linux. A result on one operating system is not evidence about the other's filesystem, trash or terminal behaviour.