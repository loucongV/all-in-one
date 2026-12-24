# Security Policy

## Supported Versions

| Version | Supported |
| --- | --- |
| `1.x` | ✅ Supported |
| `0.1.x` | ❌ Legacy prototype (no longer maintained) |

## Security Architecture

- **Local-first execution**: All AI agent CLIs, terminals, SSH sessions, database connections, and local Wiki indexes execute locally on your machine.
- **Credential isolation**: Database passwords, SSH secrets, and Vault secrets are stored in the native OS keyring (macOS Keychain, Windows Credential Manager, Linux Secret Service) or Windows DPAPI under WSL2 — never in plaintext SQLite rows.
- **Masked AI references**: Referencing Vault items or database targets in AI prompts separates masked UI badges from controlled runtime injection, and Wiki secret linting blocks accidental plaintext API keys.
- **Production safety guards**: Database connections tagged with `prod` / `生产` enforce explicit confirmation before executing write SQL statements.

## Reporting a Vulnerability

If you discover a security vulnerability, **please do not open a public GitHub issue**.

Instead, please report it privately via [GitHub Security Advisories](https://github.com/loucongV/all-in-one/security/advisories/new). Include:
- A clear description of the issue and affected component(s)
- Reproduction steps or proof-of-concept
- Expected impact and any suggested remediation

We aim to acknowledge reports within 72 hours and coordinate a fix before public disclosure.
