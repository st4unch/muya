// The Secure Enclave key of the Touch ID unlock (docs/prd-store-stays-open.md). The app makes and asks it, so that macOS shows
// the prompt in Muya's name; the daemon keeps the Password Store's key sealed for it. It is kept as bytes, not in the
// Keychain, which macOS closes to a program without a provisioning profile.

import CryptoKit
import Foundation
import LocalAuthentication

enum StoreEnclave {
    struct Key: Sendable { let bytes: Data, publicKey: Data }

    /// Whether Touch ID is set up on this Mac (a reader, an enrolled finger). Asks nobody for anything.
    static var isOffered: Bool {
        #if MUYA_TEST_HOOKS
        if withoutGate { return true }
        #endif
        return SecureEnclave.isAvailable && LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
    }

    #if MUYA_TEST_HOOKS
    /// Verify scripts have no finger: a real enclave key that asks nobody.
    private static let withoutGate = ProcessInfo.processInfo.environment["MUYA_TEST_ENCLAVE_NO_GATE"] == "1"
    #endif

    /// A new key that works only on this Mac, and after a finger that is enrolled now or the Mac's password.
    static func make() throws -> Key {
        var flags: SecAccessControlCreateFlags = [.privateKeyUsage, .biometryCurrentSet, .or, .devicePasscode]
        #if MUYA_TEST_HOOKS
        if withoutGate { flags = [.privateKeyUsage] }
        #endif
        var problem: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly, flags, &problem) else {
            throw problem?.takeRetainedValue() ?? CocoaError(.featureUnsupported)
        }
        let key = try SecureEnclave.P256.KeyAgreement.PrivateKey(accessControl: access)
        return Key(bytes: key.dataRepresentation, publicKey: key.publicKey.x963Representation)
    }

    /// Shows the Touch ID prompt and waits for it: never on the main thread.
    static func agree(key: Data, with ephemeral: Data) throws -> Data {
        let context = LAContext()
        context.localizedReason = "unlock the Password Store"
        let mine = try SecureEnclave.P256.KeyAgreement.PrivateKey(dataRepresentation: key, authenticationContext: context)
        let shared = try mine.sharedSecretFromKeyAgreement(with: P256.KeyAgreement.PublicKey(x963Representation: ephemeral))
        return shared.withUnsafeBytes { Data($0) }
    }

    static func words(_ error: Error) -> String {
        switch (error as? LAError)?.code {
        case .userCancel, .appCancel, .systemCancel: return "Touch ID was cancelled."
        case .authenticationFailed: return "Touch ID did not recognise you. Use the master password."
        case .biometryLockout: return "Touch ID is locked after too many tries. Use the master password."
        default: return "Touch ID could not be used (\(error.localizedDescription)). Use the master password."
        }
    }
}
