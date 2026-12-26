# Mini-PRD: Pi brings its own Node.js when the Mac has none

- Date: 2026-12-25
- Type: mini-PRD. It adds a downloaded runtime, so it also has the option list and the ten-year view of a large PRD
- Base: 5.0.28 (`59d8f1c`)
- Review: none by a second reader yet; the design came with the task

## 0. Intent Lock

| Field | Locked value |
|---|---|
| Actor | The operator, who presses Install in the Pi row of the Agents page |
| Success — observable, binary | On a Mac without Node.js, Install alone leads to an installed Pi. The operator never installs Node.js |
| Failure — observable, binary | A text that sends the operator to nodejs.org; a file that was not checked is run; something outside Muya's Pi folder is changed; an installed Pi stops for good because a Node.js disappeared |
| Out of scope | Bundling Node.js in the app; Node.js for anything but Pi; Macs with an Intel processor (Muya 5 is built for arm64 only: `native/app/build.sh`, `release-v5.sh`) |
| Naming | "Install Pi", "Install Node.js", "Update Node.js" |

## 1. Problem
Pi needs Node.js 22.19 or newer. Muya looked in the PATH of the login shell and in two Homebrew folders. If it found none, the row
showed "Install it from nodejs.org, then try again" and no button. A Node.js of a version manager that the login shell does not load was
not seen either, and Pi stopped when the version it ran on was removed.

## 2. Contract

**Search**, first match wins. Every candidate is run with `--version` before it counts:
1. the PATH of the login shell, `/opt/homebrew/bin`, `/usr/local/bin`;
2. the folders of nvm, fnm, Volta, asdf, mise, n and Homebrew's `node@…`, newest version first, then n's own `bin`. Folder names decide the order and drop what is
   too old; no shell and no version manager is started. `NVM_DIR`, `FNM_DIR`, `VOLTA_HOME`, `ASDF_DATA_DIR`, `MISE_DATA_DIR` and `N_PREFIX` count;
3. Muya's own copies `pi/node-v…`, newest first.

In steps 1 and 2 one candidate has 5 s, all together 10 s. In step 3 each has 30 s of its own: a hanging shim cannot hide Muya's copy, and
macOS may look at a program of that size for some seconds before its first start. For an install a
candidate also needs an npm, beside it or in the PATH.

**Install** (`background.pi.install`) does what is missing: Node.js if none is suitable or Muya's own copy is older than the pin, then Pi if
it is not installed. If only Node.js was missing, Pi is left as it is.

**Status** (`background.pi.status`) gets two optional fields: `nodeDownload: {version, mb}` when Install would download Node.js, and
`fetchingNode: true` during that step. `node` stays; `error` holds only a failed step.

| State | Row says | Button |
|---|---|---|
| Not installed, Node.js found | as before | Install Pi |
| Not installed, none found | Pi and Node.js, both sizes, both sources | Install Pi |
| Installed, no Node.js left | "Node.js is missing" | Install Node.js |
| Installed, Muya's copy older than the pin | as before, and that a newer one is there | Update Node.js |

## 3. Options

| Option | Verdict |
|---|---|
| A. Download the official build on the click, pinned by version, size and SHA-256 | **Chosen** |
| B. Bundle Node.js in the app | Rejected: about 30 MB more in every update for everyone, and a security fix of Node.js would need a release of Muya even for those who do not use Pi |
| C. Install it with Homebrew, nvm or the `.pkg` | Rejected: changes the operator's Mac, may need sudo, may not be there |
| D. Turn Pi into one file with Bun or Node's single executable | Rejected: Muya would build and sign Pi itself, and Pi's authors do not test that form |
| E. Take the newest version from `index.json` at the time of the click | Rejected: then nodejs.org decides alone what runs. A pin in the signed app is a second party |
| F. Check the PGP signature on the Mac instead of a hash | Rejected: no gpg on macOS. The signature is checked when the pin is renewed (§7) |
| G. Only search wider | Rejected alone: a Mac without Node.js stays stuck. Kept as step 1 |

Within A: `.tar.xz` (31 MB) rather than `.tar.gz` (58 MB); `/usr/bin/tar` of macOS 14 reads it. Volta's real versions
(`tools/image/node`) rather than its `bin`, whose stand-in picks a version by the folder it is started in, and may download one.

## 4. Security

| Threat | Protection |
|---|---|
| Another file from the network, a proxy or nodejs.org | Size and SHA-256 are in Muya's source and are compared before the file is unpacked |
| Being led elsewhere | https, no redirect is followed |
| Filling the disk, never ending | Stops at the pinned size; 15 min in total, 60 s without data |
| An archive that writes elsewhere | Before unpacking, every member must be a plain file, folder or symbolic link below the one expected folder, with plain characters and rights. A link must be relative, with `..` only at its beginning, and stay inside; no member may lie below a link. Everything else, hard links too, refuses the whole archive |
| A pin that was renewed with a wrong file | `codesign` must confirm Apple's Developer ID and the team of the Node.js Foundation, `HX7739G8FX`, before the first start |
| Half an install | All work is done in `pi/node.partial` (0700); the folder gets its name by one rename at the end |
| npm under a wrong Node.js | npm's program is started by the chosen Node.js, not through `env node` |
| An agent changes the Node.js that Pi runs on, for example with `npm install -g` | Muya's own copy is not in the PATH of an agent's commands |
| Changes outside | No PATH, no sudo, no file outside Muya's Pi folder. With Muya's own Node.js, npm's cache is also there and is removed afterwards |

After the install the copy is as trusted as Pi's own files: both lie in a folder that only the operator's account can write.
Nothing about the operator is sent. nodejs.org sees the address of the Mac or its proxy.

## 5. Acceptance Criteria (binary)
- [ ] AC-1: Without any Node.js, Install leads to an installed Pi whose command starts with a path in Muya's Pi folder.
- [ ] AC-2: The search keeps the order of §2; too old, broken and hanging candidates are passed over within the time limits, and Muya's own copy is found even then.
- [ ] AC-3: A wrong hash, a broken-off download, a file over the limit, a redirect, a wrong signature and a too slow server each end with their own text, and no `node-v…` folder exists afterwards.
- [ ] AC-4: An archive with `..`, an absolute path, another top folder, a link to outside or a hard link is refused before anything is unpacked.
- [ ] AC-5: Each protection of AC-3 and AC-4 has a test that fails without it.
- [ ] AC-6: The proxy of the login shell is used, `no_proxy` is respected; a proxy that does not answer is named in the text, without its password.
- [ ] AC-7: Cancel ends a running download within 1 s and leaves nothing behind.
- [ ] AC-8: If the Node.js of an installed Pi disappears, the next one is used; if there is none, the row offers "Install Node.js", which does not download Pi again.
- [ ] AC-9: An own copy older than the pin still runs Pi, the row offers "Update Node.js", and older copies are removed afterwards, except one that is in use.
- [ ] AC-10: No text sends the operator to nodejs.org.
- [ ] AC-11: One real run in a throwaway home: Node.js and Pi are downloaded, `node --version` answers, and an agent works in the sandbox on this copy.

## 6. Protection List (do not touch)
- A Mac with a suitable Node.js in the PATH: same Node.js, no download.
- The pinned `npm ci --ignore-scripts` of Pi, Pi's sign-in, its settings and conversations.
- The rules of the sandbox. Muya's Pi folder stays closed for an agent's commands there.

## 7. Ten years

| Topic | Answer |
|---|---|
| Pinned now | 26.15.1 "Lithium", maintenance from 2027-10-20, end 2029-04-30. Others: 22 ends 2027-04-30, 24 ends 2028-04-30, 27 becomes LTS on 2027-10-20 and ends 2030-04-30 ([schedule](https://github.com/nodejs/Release)) |
| When to renew | At a security release of the pinned line, before its maintenance ends, and with every new Pi whose `engines` ask for more. Installed copies then show "Update Node.js" |
| A pin nobody renews | It still installs: nodejs.org keeps old releases. It then lacks security fixes; that is the cost, not a stop |
| The Apple certificate of Node.js changes | Signatures are time-stamped, so the pinned file stays valid. A new team id is found at the next renewal and changed with it |
| nodejs.org moves or closes | Installs fail with a text; installed copies go on, and any Node.js on the Mac is used. Repair: a new address in the source |
| Version managers change their folders | That place finds nothing; the rest and Muya's copy remain |
| Node.js stops macOS builds that this macOS can start | The start check fails before the rename; keep the older pin for older systems |

### How to renew the pin
The values are `PINNED` in `native/crates/muya-core/src/background/pi_node.rs`. In an empty folder:

```sh
V=v26.15.1; F=node-$V-darwin-arm64.tar.xz; U=https://nodejs.org/dist/$V
curl -fsSO $U/$F -O $U/SHASUMS256.txt -O $U/SHASUMS256.txt.sig
mkdir -m 700 keys; curl -fsSL -o keys/pubring.kbx https://github.com/nodejs/release-keys/raw/HEAD/gpg/pubring.kbx
gpg --homedir "$PWD/keys" --verify SHASUMS256.txt.sig SHASUMS256.txt   # "Good signature"; the key must be in the README of nodejs/node
grep " $F\$" SHASUMS256.txt | shasum -a 256 -c -                         # "OK"; this hash and the size of the file go into PINNED
stat -f %z $F
```

Then run the real test, which downloads Node.js and Pi and starts both (its command is at the top of `pi_node_tests.rs`), and the tests with
the real Pi (top of `tests/background_pi.rs`) with this Node.js first in the PATH.

For 26.15.1 this was done on 2026-12-25: good signature by the release key `890C08DB8579162FEE0DF9DB8BEAB4DFCF555EF4`, which the README lists.

## 8. Risks and assumptions

| # | Assumption | What would falsify it | Then |
|---|---|---|---|
| AS1 | Networks that let npm through let nodejs.org through | Reports of "did not answer" while npm works | Any Node.js on the Mac still works; a mirror could be added |
| AS2 | A SOCKS proxy is rare. The HTTP client in the workspace is built without it | A report with that text | Switch on the client's `socks` feature; it needs no new crate |
| AS3 | Pi runs on Node.js 26 although its own lower limit is 22.19 | The real tests fail at a renewal | Pin the line before |
| AS4 | An archive with the pinned hash is harmless; the checks of its members are a second line | — | — |
