# Security

YAPP is pre-alpha: don't run it where a security flaw would hurt anyone. We still want to
hear about every one.

## Reporting a vulnerability

**Please don't open a public issue.** Report it privately through GitHub:
[Report a vulnerability](https://github.com/EliasHanken/yapp/security/advisories/new)
(the repository's Security tab → *Report a vulnerability*).

Say what you found, how to reproduce it, and what it lets an attacker do. We'll confirm
we've received it within a few days, keep you posted while we fix it, and credit you in the
advisory unless you'd rather not be named.

## Scope

Everything in this repository: the server, the desktop app, the client core, the CLI and
the protocol. The threat model is in [docs/security/threat-model.md](docs/security/threat-model.md).
