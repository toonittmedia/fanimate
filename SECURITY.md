# Security policy

## Reporting a vulnerability

Please **do not open a public issue** for security problems. Report them privately through GitHub's [private vulnerability reporting](../../security/advisories/new) for this repository.

Include what you found, how to reproduce it, and what an attacker could do with it. You will get an acknowledgement within a week.

## What counts

Fanimate opens project files that other people make, so the most important area is **file loading**: a crafted `.fnm`, Moho, Animate, SVG or PSD file that crashes the app, runs code, reads or writes files outside the project, or uses unbounded memory or time.

Installing a plugin package, and the local connection that lets another program control Fanimate, are in scope too. A plugin you run is a program with your own rights and is [not sandboxed](docs/plugins.md#not-a-sandbox). The Fanimate Hub server will be in scope once it exists.

## Supported versions

Fanimate is in alpha. Until 1.0, fixes go into `main` and ship in the next release. Older releases are not patched.
