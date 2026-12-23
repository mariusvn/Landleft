# Security

landleft can be opened to a network and holds accounts, so security reports matter.

## Reporting a problem
Please do not open a public issue. Use **Security → Report a vulnerability** in this repository: only the maintainer sees it. Say what an
attacker could do, how to reproduce it, and the version.

Never attach a world: it holds its users and their hashed passwords.

## Versions
Only the latest release gets corrections.

## What to expect of a server
- By default it only answers the computer it runs on. Opening it to a network or to the internet is a choice, refused while the owner
  has no password. For the internet, landleft asks the router to open one port, and closes it when the server stops.
- Without a certificate, passwords travel in clear on the network: use `--certificate` and `--key`, or a network you trust.
- It is made for a group of friends: on the internet, give each account a password used nowhere else.
