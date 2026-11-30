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
sockets. Reports that matter most:

- a session reading or changing what the access rules say it may not: another
  project's topics, processes or views;
- anything that lets another local user, or a process outside godel, reach the
  daemon's sockets or its store;
- a hook, plugin or installed setting that runs something the user did not ask
  for, or leaks a session's input.

## Supported versions

Only the latest commit on `main` is supported; there are no releases yet.
