# Reporting a security issue

If a bug could expose credentials, let someone access a different profile, or run untrusted code, report it privately. Please keep the details out of issues, pull requests, public discussions and build logs.

## Contact the maintainer

1. On this repository's GitHub page, open **Security → Advisories → Report a vulnerability** if available.
2. If the button is missing, ask [@haaihond](https://github.com/haaihond) for a private reporting channel. A public request should say only “Please provide a private security contact.” Leave out the affected feature, version and reproduction steps.
3. In the private report, include the build version or commit, operating system, affected component, likely impact and the shortest reproduction you can provide with a disposable profile.

Use invented account and media data. Replace private addresses, paths, cookies, tokens, signed links and provider credentials with placeholders. Keep database files, full logs, crash dumps and actual keys on your device.

## What to do after an exposure

Revoke compromised tokens or sessions at the provider and rotate exposed keys immediately. Tell the maintainer privately where the exposure occurred, including any affected commits, builds or downloads. Removing a value from the latest commit can leave older copies accessible.

## Versions

This project is in development. Please identify the exact revision you tested. Fixes target the current `main` branch. There is no supported stable release or backport schedule yet.
