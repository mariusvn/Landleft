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
- Over the internet, editors only log in with OAuth 2.0, in the browser. The login page proves that it knows the password without sending
  it (SCRAM-SHA-256); plain passwords and personal addresses are refused.
- **Nothing else is encrypted there.** Whoever can listen on the way can read the world and take the access token of an editor, which works
  until a new password is set for that account; whoever can alter the exchange can alter the login page too. It is
  made for a group of friends.
- On a home network, programs may still send a plain password. To encrypt everything, `landleft serve` takes `--certificate` and `--key`.
