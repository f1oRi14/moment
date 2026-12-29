# Security

If you find a security problem, please do not open a public issue. Use
[Report a vulnerability](https://github.com/f1oRi14/moment/security/advisories/new)
instead: only the author can read it.

Only the latest version gets fixes. moment tells when there is a new one.

What moment does with the network: it asks GitHub for the latest version when it starts,
and downloads it only when you accept. Each version is signed with a key that is not on
GitHub, and moment refuses anything that is not signed with it. If FFmpeg is missing, it also
downloads it from here, and compares it with a fixed SHA-256. Clips and settings never
leave the PC.

moment opens videos with Windows and with FFmpeg. The updates replace `moment.exe` only.
