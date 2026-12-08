// e2e helper (AC49 / AC59b): `impostor <socket> <log>` listens where the e2e ptyd's socket belongs and logs what
// muyad sends ("accept", "frame <type>", "eof"); it never answers. Test tool, not shipped.
import Foundation
signal(SIGPIPE, SIG_IGN)

let a = CommandLine.arguments
guard a.count == 3 else { FileHandle.standardError.write(Data("usage: impostor <socket> <log>\n".utf8)); exit(64) }
let path = a[1]
let logFile = fopen(a[2], "a")!
setvbuf(logFile, nil, _IOLBF, 0)
func log(_ s: String) { fputs(s + "\n", logFile) }

let fd = socket(AF_UNIX, SOCK_STREAM, 0)
var addr = sockaddr_un(); addr.sun_family = sa_family_t(AF_UNIX)
let bytes = Array(path.utf8CString)
guard bytes.count <= 104 else { log("path too long"); exit(2) }
withUnsafeMutablePointer(to: &addr.sun_path) { $0.withMemoryRebound(to: CChar.self, capacity: 104) { p in for (i, b) in bytes.enumerated() { p[i] = b } } }
let rc = withUnsafePointer(to: &addr) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }
guard rc == 0, listen(fd, 8) == 0 else { log("bind failed: \(String(cString: strerror(errno)))"); exit(2) }
log("listening pid=\(getpid())")

while true {
    let c = accept(fd, nil, nil)
    if c < 0 { continue }
    log("accept")
    Thread.detachNewThread {
        var buf = Data(), chunk = [UInt8](repeating: 0, count: 65536)
        while true {
            let n = read(c, &chunk, chunk.count)
            if n <= 0 { log("eof"); close(c); return }
            buf.append(contentsOf: chunk[0..<n])
            while buf.count >= 4 {
                let len = Int(buf.prefix(4).reduce(0) { ($0 << 8) | UInt32($1) })
                if buf.count < 4 + len { break }
                let body = buf.subdata(in: 4..<(4 + len)); buf = buf.subdata(in: (4 + len)..<buf.count)
                let o = body.first == 1 ? (try? JSONSerialization.jsonObject(with: body.dropFirst())) as? [String: Any] : nil
                log("frame \(o?["type"] as? String ?? "binary")")
            }
        }
    }
}
