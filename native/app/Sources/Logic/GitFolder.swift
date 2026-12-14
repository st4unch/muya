import Foundation

/// What the New agent sheet needs to know about a folder before it offers a worktree.
enum GitFolder {
    /// True when `path` is inside a git work tree (a `.git` directory or file, as in a linked worktree, on the way up).
    static func isRepo(_ path: String) -> Bool {
        var url = URL(fileURLWithPath: path).standardizedFileURL
        var isDir: ObjCBool = false
        guard !path.isEmpty, FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir), isDir.boolValue else { return false }
        while true {
            if FileManager.default.fileExists(atPath: url.appendingPathComponent(".git").path) { return true }
            let parent = url.deletingLastPathComponent()
            if parent.path == url.path { return false }
            url = parent
        }
    }

    /// git's own words, made readable: the two things an operator can run into are a branch that is already in use and a bad name.
    static func worktreeMessage(_ raw: String, branch: String) -> String {
        let m = raw.lowercased()
        if m.contains("already checked out") || m.contains("already used by worktree") {
            return "Branch \(branch) is already checked out in another worktree. Pick a different branch name."
        }
        if m.contains("already exists") {
            return "A worktree for \(branch) already exists. Pick a different branch name."
        }
        if m.contains("not a git repository") { return "This folder is not a git repository." }
        return raw.hasPrefix("git worktree add failed") ? raw : "Could not create the worktree: \(raw)"
    }
}
