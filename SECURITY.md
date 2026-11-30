# Security

## Reporting a vulnerability

Please report security problems privately, not in a public issue: open the
repository's **Security** tab and choose **Report a vulnerability**. Only the
maintainer sees the report.

Include what you found, how to reproduce it, and what an attacker could do
with it. godel is maintained by one person, so replies are best effort; you
will get an answer before any fix is made public, and credit if you want it.

## What is in scope

godel runs a daemon as your user and lets agent sessions talk to it over local
sockets. Anything running as your user can reach those sockets by design, so
the access rules between sessions keep agents tidy; they are not a security
boundary. A session getting past them is a bug: open an issue.

Reports that matter most:

- anything that lets another local user, or another machine, reach the daemon's
  sockets or its store;
- a hook, plugin or installed setting that runs something the user did not ask
  for, or leaks a session's input.

## Supported versions

Only the latest commit on `main` is supported; there are no releases yet.
