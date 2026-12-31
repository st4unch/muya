// The calls the SSH page makes to the daemon, on top of an abstract `SSHRpc` (the app passes the Store's
// `call`; tests and the screenshot harness pass an in-memory fake). muyad has none of these methods yet:
// every one then answers "unknown method" and the page shows the "not wired yet" state. The names below are
// the proposal for the daemon side (see ssh-ui.summary.md).

import Foundation

struct RpcFailure: Error, Equatable {
    enum Kind { case refused, neverSent, noAnswer }
    var message: String
    /// `noAnswer`: the call went out, so the daemon may have done it.
    var kind = Kind.refused
}

@MainActor
protocol SSHRpc: AnyObject {
    func call(_ method: String, _ params: [String: Any], done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void)
}

enum SSHMethod {
    static let serversList = "ssh.servers.list", serversSave = "ssh.servers.save", serversDelete = "ssh.servers.delete"
    static let psmpList = "ssh.psmp.list", psmpSave = "ssh.psmp.save", psmpDelete = "ssh.psmp.delete"
    static let connect = "ssh.connect"
    static let cyberarkSearch = "cyberark.accounts.search"
    static let vaultList = "vault.list", vaultUnlock = "vault.unlock", vaultAdd = "vault.add", vaultUpdate = "vault.update", vaultReveal = "vault.reveal", vaultSave = "vault.save", vaultRemove = "vault.remove", vaultLock = "vault.lock", exportBackup = "vault.export_backup", exportCred = "vault.export_cred", exportMaster = "vault.export_master", importKey = "vault.import_key", importSecret = "vault.import_secret", touchIdEnable = "vault.touchid.enable", touchIdDisable = "vault.touchid.disable", touchIdRequest = "vault.touchid.request", vaultStatus = "vault.status", vaultInit = "vault.init"
    static let vaultChangeMaster = "vault.change_password", vaultPutBackSeen = "vault.put_back_seen"
}

@MainActor
final class SSHService {
    private let rpc: SSHRpc
    init(rpc: SSHRpc) { self.rpc = rpc }

    func servers(_ done: @escaping @MainActor (PaneState<[SSHServer]>) -> Void) {
        rpc.call(SSHMethod.serversList, [:]) { r in
            switch r {
            case let .success(v): done(.ready(Self.objects(v).compactMap(SSHServer.init(json:))))
            case let .failure(e): done(SSHErrorMap.classify(e.message))
            }
        }
    }

    func profiles(_ done: @escaping @MainActor (PaneState<[PSMPProfile]>) -> Void) {
        rpc.call(SSHMethod.psmpList, [:]) { r in
            switch r {
            case let .success(v): done(.ready(Self.objects(v).compactMap(PSMPProfile.init(json:))))
            case let .failure(e): done(SSHErrorMap.classify(e.message))
            }
        }
    }

    /// The daemon opens the terminal (password injected there) and tells the app by `muya://terminal-opened`;
    /// the reply carries the session id so the page can bring that tab forward.
    func connect(server id: String, cols: Int, rows: Int, _ done: @escaping @MainActor (Result<UInt64, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.connect, ["id": id, "cols": cols, "rows": rows]) { r in
            switch r {
            case let .success(v): done(.success(((v as? [String: Any])?["session"] as? NSNumber)?.uint64Value ?? 0))
            case let .failure(e): done(.failure(e))
            }
        }
    }

    func save(server: SSHServer, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.serversSave, ["server": server.json()]) { done($0.map { _ in () }) }
    }

    func delete(server id: String, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.serversDelete, ["id": id]) { done($0.map { _ in () }) }
    }

    func save(profile: PSMPProfile, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.psmpSave, ["profile": profile.json()]) { done($0.map { _ in () }) }
    }

    func delete(profile id: String, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.psmpDelete, ["id": id]) { done($0.map { _ in () }) }
    }

    func searchAccounts(_ query: String, _ done: @escaping @MainActor (PaneState<[CyberArkAccount]>) -> Void) {
        rpc.call(SSHMethod.cyberarkSearch, ["query": query]) { r in
            switch r {
            case let .success(v): done(.ready(Self.objects(v).compactMap(CyberArkAccount.init(json:))))
            case let .failure(e): done(SSHErrorMap.classify(e.message))
            }
        }
    }

    func secrets(_ done: @escaping @MainActor (PaneState<[SecretMeta]>) -> Void) {
        rpc.call(SSHMethod.vaultList, [:]) { r in
            switch r {
            case let .success(v): done(.ready(Self.objects(v).compactMap(SecretMeta.init(json:))))
            case let .failure(e): done(SSHErrorMap.classify(e.message))
            }
        }
    }

    /// What the Password Store needs to know before it asks: is there a store, is it open, can Touch ID be tried.
    struct VaultStatus: Equatable {
        var initialized = true, unlocked = false, biometricAvailable = false
        /// Tells one password generation of the file from the next; whether the file has one from before the last change.
        var saltDigest: String?, earlierPassword = false, changing = false
        /// Names of entries that an older copy of Muya had lost or set back, until `putBackSeen`.
        var putBack: [String] = []
        /// What the daemon's own last change ended with, if the file still is the one it wrote. `nil`: the daemon does not tell.
        var lastChange: LastChange?
        enum LastChange: Equatable { case none, ended(ChangeMasterPassword.Outcome) }
        init() {}
        init(json: Any) {
            let o = json as? [String: Any] ?? [:]
            initialized = o["initialized"] as? Bool ?? true
            unlocked = o["unlocked"] as? Bool ?? false
            biometricAvailable = o["biometricAvailable"] as? Bool ?? false
            // Empty: the daemon could not read the file, which says nothing about its password.
            saltDigest = (o["saltDigest"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            earlierPassword = o["earlierPassword"] as? Bool ?? false
            changing = o["changing"] as? Bool ?? false
            putBack = o["putBack"] as? [String] ?? []
            if let last = o["lastChange"] {
                let mine = saltDigest != nil && (last as? [String: Any])?["saltDigest"] as? String == saltDigest
                lastChange = mine ? .ended(ChangeMasterPassword.changed(last)) : LastChange.none
            }
        }
    }

    func vaultStatus(_ done: @escaping @MainActor (VaultStatus) -> Void) {
        readVaultStatus { r in done((try? r.get()) ?? VaultStatus()) }
    }

    func readVaultStatus(_ done: @escaping @MainActor (Result<VaultStatus, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.vaultStatus, [:]) { r in done(r.map { VaultStatus(json: $0) }) }
    }

    /// One call without a time limit of its own; `MasterPasswordChange` decides what a missing answer means.
    func changePassword(current: SecretBuffer, new: SecretBuffer, _ done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.vaultChangeMaster, ["current": current.reveal(), "new": new.reveal()], done: done)
        current.wipe(); new.wipe()
    }

    /// Unlocks with the master password (the text is wiped by the caller's buffer right after the call) or, with
    /// `biometric`, with Touch ID. `done` carries the note about turning Touch ID on, if it was asked for.
    func unlock(master: SecretBuffer? = nil, biometric: Bool = false, enableTouchId: Bool = false, _ done: @escaping @MainActor (Result<String?, RpcFailure>) -> Void) {
        if biometric { return unlockWithTouchId { done($0.map { nil }) } }
        rpc.call(SSHMethod.vaultUnlock, ["master": master?.reveal() ?? ""]) { r in
            master?.wipe()
            guard case .success = r, enableTouchId else { return done(r.map { _ in nil }) }
            self.setTouchId(true) { t in
                if case let .failure(e) = t { done(.success(e.message)) } else { done(.success(nil)) }
            }
        }
    }

    /// The daemon says what to ask, the enclave answers after the prompt, and the answer opens the store.
    private func unlockWithTouchId(_ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        let rpc = rpc
        rpc.call(SSHMethod.touchIdRequest, [:]) { r in
            guard case let .success(v) = r else { return done(r.map { _ in () }) }
            guard let o = v as? [String: Any], let ephemeral = o["ephemeral"] as? String, let from = Data(base64Encoded: ephemeral),
                  let key = (o["enclaveKey"] as? String).flatMap({ Data(base64Encoded: $0) })
            else { return done(.failure(RpcFailure(message: "The Touch ID key of this Mac cannot be read. Turn Touch ID off and on again."))) }
            Self.offMain({ try StoreEnclave.agree(key: key, with: from).base64EncodedString() }) { answer in
                switch answer {
                case let .success(shared): rpc.call(SSHMethod.vaultUnlock, ["biometric": true, "ephemeral": ephemeral, "shared": shared]) { r in done(r.map { _ in () }) }
                case let .failure(e): done(.failure(e))
                }
            }
        }
    }

    /// The enclave waits for the person: that must not stop the window.
    private static func offMain<T: Sendable>(_ work: @escaping @Sendable () throws -> T, _ done: @escaping @MainActor (Result<T, RpcFailure>) -> Void) {
        DispatchQueue.global(qos: .userInitiated).async {
            let r = Result(catching: work).mapError { RpcFailure(message: StoreEnclave.words($0)) }
            DispatchQueue.main.async { MainActor.assumeIsolated { done(r) } }
        }
    }

    /// Creates the store (a Mac with no `muya-ssh-vault.enc` yet) and leaves it open.
    func createStore(master: SecretBuffer, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.vaultInit, ["master": master.reveal()]) { r in master.wipe(); done(r.map { _ in () }) }
    }

    /// Adds (`id` empty) or edits (`id` set) a stored secret. The buffer is wiped before `done` runs, success or not.
    func save(id: String, label: String, username: String, group: String, description: String, kind: String, value: SecretBuffer, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        var params: [String: Any] = ["label": label, "username": username, "group": group, "description": description, "secretKind": kind, "secret": value.reveal()]
        if !id.isEmpty { params["id"] = id }
        rpc.call(SSHMethod.vaultSave, params) { r in
            value.wipe()
            done(r.map { _ in () })
        }
        // `params` still holds the revealed String until it goes out of scope; the buffer itself is wiped
        // above as soon as the reply arrives, and the page clears its field right after submitting.
    }

    /// The stored value of one secret, for the operator's eye / copy / edit. Only the Password Store tab asks.
    func reveal(id: String, _ done: @escaping @MainActor (Result<String, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.vaultReveal, ["id": id]) { r in done(r.map { $0 as? String ?? "" }) }
    }

    func remove(id: String, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.vaultRemove, ["id": id]) { r in done(r.map { _ in () }) }
    }

    func putBackSeen(_ names: [String], _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.vaultPutBackSeen, ["names": names]) { r in done(r.map { _ in () }) }
    }

    /// Classic's Export backup: the sealed store file copied to `dest` (needs the master password to open).
    func exportBackup(dest: String, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.exportBackup, ["dest": dest]) { r in done(r.map { _ in () }) }
    }

    /// Classic's "Export master password" (create screen): the typed master as plain text in `dest`. The buffer is wiped after the call.
    func exportMaster(dest: String, master: SecretBuffer, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.exportMaster, ["dest": dest, "master": master.reveal()]) { r in master.wipe(); done(r.map { _ in () }) }
    }

    /// Classic's per-card Export: the secret as plain text in the file the operator picked.
    func exportCred(id: String, dest: String, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.exportCred, ["id": id, "dest": dest]) { r in done(r.map { _ in () }) }
    }

    /// Import SSH key (`secretKind` nil) or Import credential from a file the operator picked.
    func importFile(label: String, username: String, secretKind: String?, description: String, group: String, path: String, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        var p: [String: Any] = ["label": label, "username": username, "srcPath": path]
        if let secretKind { p["secretKind"] = secretKind; p["description"] = description; p["group"] = group }
        rpc.call(secretKind == nil ? SSHMethod.importKey : SSHMethod.importSecret, p) { r in done(r.map { _ in () }) }
    }

    /// Turns the Touch ID unlock on (store must be open) or off.
    func setTouchId(_ on: Bool, newKey: @escaping @Sendable () throws -> StoreEnclave.Key = StoreEnclave.make, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        guard on else { return rpc.call(SSHMethod.touchIdDisable, [:]) { r in done(r.map { _ in () }) } }
        let rpc = rpc
        Self.offMain({ try newKey() }) { key in
            switch key {
            case let .success(k): rpc.call(SSHMethod.touchIdEnable, ["enclaveKey": k.bytes.base64EncodedString(), "publicKey": k.publicKey.base64EncodedString()]) { r in done(r.map { _ in () }) }
            case let .failure(e): done(.failure(e))
            }
        }
    }

    func lock(_ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call(SSHMethod.vaultLock, [:]) { r in done(r.map { _ in () }) }
    }

    private static func objects(_ v: Any) -> [[String: Any]] {
        if let a = v as? [[String: Any]] { return a }
        if let o = v as? [String: Any] { for k in ["servers", "profiles", "accounts", "secrets", "items"] { if let a = o[k] as? [[String: Any]] { return a } } }
        return []
    }
}

/// An in-memory daemon for tests and the screenshot harness. All data is SYNTHETIC: documentation names and
/// the reserved 192.0.2.0/24 and example.test ranges, placeholder secret names, no values.
@MainActor
final class FakeSSHRpc: SSHRpc {
    enum Mode { case working, unwired, locked }

    var mode: Mode
    var servers: [[String: Any]]
    var profiles: [[String: Any]]
    var secrets: [[String: Any]]
    var accounts: [[String: Any]]
    private(set) var calls: [String] = []
    private(set) var lastSecretParam: String?
    var unlocks = 0, changes = 0
    /// The server id of the last `ssh.connect` (the daemon opens the tab).
    private(set) var lastConnect: String?
    var touchId = false

    init(mode: Mode = .working) {
        self.mode = mode
        servers = [
            ["id": "s1", "label": "Build host", "host": "build.example.test", "port": 22, "username": "ci", "connectionType": "direct", "credentialSource": ["kind": "prompt"], "agentAccess": true, "group": "Lab"],
            ["id": "s2", "label": "Edge router", "host": "192.0.2.10", "port": 2222, "username": "admin", "connectionType": "direct", "credentialSource": ["kind": "local", "localCredId": "lab-admin"], "group": "Lab"],
            ["id": "s3", "label": "Core DB", "host": "db.example.test", "port": 22, "username": "dba", "connectionType": "psmp", "psmpProfileId": "p1", "credentialSource": ["kind": "cyberark", "cyberarkAccountId": "acc-1"], "group": "Production"],
            ["id": "s4", "label": "", "host": "198.51.100.7", "port": 22, "username": "deploy", "connectionType": "direct", "credentialSource": ["kind": "prompt"], "agentAdded": true, "group": ""],
        ]
        profiles = [["id": "p1", "label": "Lab PSMP", "psmpAddress": "psmp.example.test", "vaultUser": "svc-ops", "userDelim": "@", "paramDelim": "#", "scpOptions": "-O"]]
        secrets = [
            ["id": "k1", "label": "lab-admin", "username": "admin", "group": "Lab", "description": "Edge router login", "secretKind": "password", "_value": "test-pass-1"],
            ["id": "k2", "label": "ci-deploy-key", "username": "ci", "group": "Lab", "description": "Build host key", "secretKind": "key", "_value": "test-key-2"],
            ["id": "k3", "label": "registry-token", "username": "", "group": "", "description": "", "secretKind": "token", "_value": "test-token-3"],
        ]
        accounts = [
            ["id": "acc-1", "name": "Operating System-UnixSSH-db.example.test-dba", "address": "db.example.test", "username": "dba", "safe": "DB-Prod", "platform_id": "UnixSSH"],
            ["id": "acc-2", "name": "Operating System-UnixSSH-192.0.2.10-admin", "address": "192.0.2.10", "username": "admin", "safe": "Network-Lab", "platform_id": "UnixSSH"],
        ]
    }

    func call(_ method: String, _ params: [String: Any], done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        calls.append(method)
        if method == SSHMethod.vaultAdd || method == SSHMethod.vaultUpdate || method == SSHMethod.vaultSave { lastSecretParam = params["secret"] as? String }
        if mode == .unwired { return done(.failure(RpcFailure(message: "unknown method '\(method)'"))) }
        let vaultCall = method.hasPrefix("vault.") || method == SSHMethod.cyberarkSearch
        if mode == .locked, vaultCall, ![SSHMethod.vaultUnlock, SSHMethod.vaultStatus, SSHMethod.vaultChangeMaster].contains(method) { return done(.failure(RpcFailure(message: "password store is locked — ask the operator to unlock it: the Unlock button at the bottom of Muya's Control page, or the Password Store tab; it stays open until this Mac is locked and unused for 15 minutes"))) }
        switch method {
        case SSHMethod.connect:
            lastConnect = params["id"] as? String
            done(.success(["session": 7]))
        case SSHMethod.serversList: done(.success(servers))
        case SSHMethod.serversSave:
            var s = params["server"] as? [String: Any] ?? [:]
            if (s["id"] as? String ?? "").isEmpty { s["id"] = "s\(servers.count + 1)" }
            servers.removeAll { $0["id"] as? String == s["id"] as? String }
            servers.append(s)
            done(.success(["id": s["id"] ?? ""]))
        case SSHMethod.serversDelete:
            servers.removeAll { $0["id"] as? String == params["id"] as? String }
            done(.success([String: Any]()))
        case SSHMethod.psmpList: done(.success(profiles))
        case SSHMethod.psmpSave:
            var p = params["profile"] as? [String: Any] ?? [:]
            if (p["id"] as? String ?? "").isEmpty { p["id"] = "p\(profiles.count + 1)" }
            profiles.removeAll { $0["id"] as? String == p["id"] as? String }
            profiles.append(p)
            done(.success(["id": p["id"] ?? ""]))
        case SSHMethod.psmpDelete:
            profiles.removeAll { $0["id"] as? String == params["id"] as? String }
            done(.success([String: Any]()))
        case SSHMethod.cyberarkSearch:
            let q = (params["query"] as? String ?? "").lowercased()
            done(.success(accounts.filter { a in ["name", "address", "username", "safe"].contains { (a[$0] as? String ?? "").lowercased().contains(q) } }))
        case SSHMethod.vaultList: done(.success(secrets.map { $0.filter { $0.key != "_value" } }))
        case SSHMethod.vaultStatus: done(.success(["initialized": true, "unlocked": mode != .locked, "biometricAvailable": touchId, "saltDigest": "\(changes)", "earlierPassword": false, "changing": false]))
        case SSHMethod.vaultChangeMaster:
            // The mock's current password is "current".
            guard params["current"] as? String == "current" else { return done(.failure(RpcFailure(message: ChangeMasterPassword.wrongCurrent))) }
            changes += 1
            done(.success(["changed": true, "unlocked": mode != .locked, "touchId": NSNull(), "notes": [String]()]))
        case SSHMethod.vaultUnlock: unlocks += 1; mode = .working; done(.success(["unlocked": true]))
        case SSHMethod.vaultInit: mode = .working; done(.success([String: Any]()))
        case SSHMethod.vaultAdd:
            secrets.append(["id": "k\(secrets.count + 1)", "label": params["label"] ?? "", "description": params["description"] ?? "", "secretKind": params["secretKind"] ?? "password", "_value": params["secret"] ?? ""])
            done(.success([String: Any]()))
        case SSHMethod.vaultUpdate: done(.success([String: Any]()))
        case SSHMethod.vaultSave:
            var e: [String: Any] = ["label": params["label"] ?? "", "username": params["username"] ?? "", "group": params["group"] ?? "", "description": params["description"] ?? "", "secretKind": params["secretKind"] ?? "password", "_value": params["secret"] ?? ""]
            let id = params["id"] as? String ?? ""
            e["id"] = id.isEmpty ? "k\(secrets.count + 1)" : id
            secrets.removeAll { $0["id"] as? String == e["id"] as? String }
            secrets.append(e)
            done(.success(e["id"] ?? ""))
        case SSHMethod.vaultReveal:
            if let s = secrets.first(where: { $0["id"] as? String == params["id"] as? String }) { done(.success(s["_value"] as? String ?? "")) }
            else { done(.failure(RpcFailure(message: "credential not found"))) }
        case SSHMethod.vaultRemove:
            secrets.removeAll { $0["id"] as? String == params["id"] as? String }
            done(.success(NSNull()))
        case SSHMethod.vaultLock: mode = .locked; done(.success(NSNull()))
        case SSHMethod.exportBackup, SSHMethod.exportCred, SSHMethod.exportMaster: done(.success(NSNull()))
        case SSHMethod.importKey, SSHMethod.importSecret:
            secrets.append(["id": "k\(secrets.count + 1)", "label": params["label"] ?? "", "username": params["username"] ?? "", "group": params["group"] ?? "", "description": params["description"] ?? "", "secretKind": params["secretKind"] ?? "key", "_value": "imported"])
            done(.success("k"))
        case SSHMethod.touchIdEnable: touchId = true; done(.success(NSNull()))
        case SSHMethod.touchIdDisable: touchId = false; done(.success(NSNull()))
        default: done(.failure(RpcFailure(message: "unknown method '\(method)'")))
        }
    }
}
