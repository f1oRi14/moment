# Security

If you find a security problem, please do not open a public issue. Use
[Report a vulnerability](https://github.com/f1oRi14/moment/security/advisories/new)
instead: only the author can read it.

Only the latest version gets fixes. moment tells when there is a new one.

What moment does with the network: it asks GitHub for the latest version when it starts,
and downloads it only when you accept. Each version is signed with a key that is not on
GitHub, and moment refuses anything that is not signed with it. Clips and settings never
leave the PC.

moment opens videos with Windows and with the FFmpeg that comes in the ZIP. The updates
replace `moment.exe` only, so a new FFmpeg needs the whole ZIP.
