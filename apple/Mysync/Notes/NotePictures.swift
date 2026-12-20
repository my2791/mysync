import Combine
import ImageIO
import MysyncCore
import UIKit

// A picture in a note is a file of the account, attached to the note. The
// note's text holds a Markdown image whose address is the file's id,
// ![name](mysync-file:ID), and the editor shows the picture in its place.
// So the picture is encrypted, synced and deleted as files are, and the
// note stays plain text. The web app's counterpart is
// app-web/src/notes/images.js.

/// Why a picture was not added, in words.
struct PictureProblem: LocalizedError {
    let text: String

    var errorDescription: String? { text }
}

/// What went wrong with a picture, as a sentence. A server that cannot be
/// reached is said as that: a picture needs it, both ways.
func pictureProblem(_ error: Error) -> String {
    if error is URLError {
        return "The server could not be reached: a picture is sent to it when it is added."
    }
    return words(error)
}

/// A picture as the editor shows it. To the text view it is one character,
/// as a link to a note is: the cursor steps over it, Backspace removes it.
final class NotePicture: NSTextAttachment {
    /// Its name holds no square bracket (`markdown` writes none): a "![" typed
    /// earlier on the line is no part of the picture that follows it.
    static let pattern = try! NSRegularExpression(pattern: "!\\[([^\\[\\]\\n]*)\\]\\(mysync-file:([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\\)")
    /// No picture is shown taller than this.
    private static let tallest: CGFloat = 420

    /// The Markdown it stands for, as the note's text has it.
    let text: String
    /// The name the text gives it.
    let name: String
    /// The file it is.
    let id: String
    private var drawn: String?

    init(text: String, name: String, id: String) {
        self.text = text
        self.name = name
        self.id = id
        super.init(data: nil, ofType: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("not used")
    }

    /// The Markdown for a file as a picture: square brackets in its name
    /// would end the name early.
    static func markdown(id: String, name: String) -> String {
        let plain = name.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")")
            .components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
        return "![\(plain)](mysync-file:\(id))"
    }

    /// A name short enough to leave room for what is said after it: how
    /// the picture stands is what the label is for.
    private static func short(_ name: String) -> String {
        name.count > 24 ? String(name.prefix(23)) + "…" : name
    }

    /// Draws it as it stands now, no wider than `width`. False if it
    /// already looks like that.
    func draw(_ shown: NotePictureStore.Shown, width: CGFloat, traits: UITraitCollection) -> Bool {
        let says: String
        switch shown {
        case .picture(let picture, let version):
            let key = "picture \(version) \(Int(width))"
            if key == drawn { return false }
            drawn = key
            let scale = min(1, width / max(picture.size.width, 1), Self.tallest / max(picture.size.height, 1))
            image = picture
            bounds = CGRect(x: 0, y: 0, width: floor(picture.size.width * scale), height: floor(picture.size.height * scale))
            return true
        case .waiting(let file):
            says = "\(Self.short(file)) (fetching)"
        case .missing:
            says = name.isEmpty ? "picture not found" : "\(Self.short(name)) (picture not found)"
        case .failed(let file, let why):
            says = "\(Self.short(file)) (\(why))"
        }
        let key = "\(says) \(traits.userInterfaceStyle.rawValue) \(MarkdownStyle.body.pointSize)"
        if key == drawn { return false }
        drawn = key
        let font = MarkdownStyle.body.withSize(MarkdownStyle.body.pointSize * 0.9)
        let label = NSAttributedString(string: says, attributes: [.font: font, .foregroundColor: UIColor.secondaryLabel])
        let size = label.size()
        let box = CGSize(width: ceil(size.width) + 16, height: ceil(MarkdownStyle.body.lineHeight) + 4)
        image = UIGraphicsImageRenderer(size: box).image { _ in
            traits.performAsCurrent {
                UIColor.separator.setStroke()
                let border = UIBezierPath(roundedRect: CGRect(origin: .zero, size: box).insetBy(dx: 0.5, dy: 0.5), cornerRadius: 7)
                border.setLineDash([4, 3], count: 2, phase: 0)
                border.stroke()
                label.draw(at: CGPoint(x: 8, y: (box.height - size.height) / 2))
            }
        }
        bounds = CGRect(x: 0, y: MarkdownStyle.body.descender - 2, width: box.width, height: box.height)
        return true
    }
}

/// What the editor asks of the screen around it about pictures, and what
/// that screen asks of the editor.
final class NotePictureRequests {
    /// "Picture" was chosen: let a picture be picked.
    var choose: () -> Void = {}
    /// A picture was pasted: keep it and show it.
    var add: (Data) -> Void = { _ in }
    /// Set by the editor: remembers where the cursor is now, for a picture
    /// that is on its way, and gives a ticket for that place.
    var place: () -> Int? = { nil }
    /// Set by the editor: puts this Markdown where the ticket's place is by
    /// now, or where the cursor is without one. False when the editor is
    /// gone: the note was closed meanwhile.
    var insert: (String, Int?) -> Bool = { _, _ in false }
}

/// The pictures of the notes on this device: which there are, and each one
/// itself, fetched when a note shows it. Used from the main thread only.
final class NotePictureStore {
    /// How a picture stands.
    enum Shown {
        /// There to be shown; the text tells one version of the file from another.
        case picture(UIImage, String)
        /// Being fetched; the file's name.
        case waiting(String)
        /// No such picture among the files.
        case missing
        /// It could not be fetched or read: the file's name, and why in a word or two.
        case failed(String, String)
    }

    /// The most a picture in a note may weigh, as in the web app.
    static let limit = 32 * 1024 * 1024
    /// What a browser can show, so that every device shows the same.
    private static let kinds: Set<String> = ["image/jpeg", "image/png", "image/gif", "image/webp", "image/avif"]

    /// A picture was fetched, or a sync may have brought or taken one.
    let changed = PassthroughSubject<Void, Never>()

    private struct Record: Decodable {
        struct Fields: Decodable {
            let name: String
            let folder: Bool
            let trashed: Int64?
            let data: Summary?
        }
        struct Summary: Decodable {
            let key: String
            let mime: String?
        }
        let id: String
        let fields: Fields
    }

    private final class Kept {
        let key: String
        let picture: UIImage

        init(key: String, picture: UIImage) {
            self.key = key
            self.picture = picture
        }
    }

    private let replica: Replica
    private let info: SessionInfo
    /// The files by id, read when first asked for and again after a change.
    private var files: [String: Record]?
    /// The system lets go of these when the device runs short of room.
    private let kept = NSCache<NSString, Kept>()
    private var fetching = Set<String>()
    private var failed: [String: (key: String, why: String)] = [:]

    init(replica: Replica, info: SessionInfo) {
        self.replica = replica
        self.info = info
    }

    private func picture(_ id: String) -> (name: String, key: String)? {
        if files == nil {
            let records = (try? JSONDecoder().decode([Record].self, from: Data(replica.fileRecords().utf8))) ?? []
            files = Dictionary(records.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        }
        guard let found = files?[id], !found.fields.folder, found.fields.trashed == nil,
              let data = found.fields.data, Self.kinds.contains(data.mime ?? "") else { return nil }
        return (found.fields.name, data.key)
    }

    /// How the picture stands now. One that is not here yet is fetched,
    /// and `changed` says when it is.
    func shown(_ id: String) -> Shown {
        guard let file = picture(id) else { return .missing }
        if let here = kept.object(forKey: id as NSString), here.key == file.key { return .picture(here.picture, file.key) }
        if let problem = failed[id], problem.key == file.key { return .failed(file.name, problem.why) }
        fetch(id, key: file.key)
        return .waiting(file.name)
    }

    private func fetch(_ id: String, key: String) {
        guard fetching.insert(id).inserted else { return }
        let (replica, chunks) = (replica, PictureChunks(info: info))
        Task { @MainActor [weak self] in
            var picture: UIImage?
            var why = "cannot be shown"
            do {
                let manifest = try replica.fileManifest(id: id, key: key)
                let bytes = try await chunks.fetch(manifest)
                picture = await Task.detached { pictureToShow(bytes) }.value
            } catch {
                why = error is URLError ? "needs the server" : "could not be fetched"
            }
            guard let self else { return }
            self.fetching.remove(id)
            if let picture {
                self.kept.setObject(Kept(key: key, picture: picture), forKey: id as NSString)
                self.failed[id] = nil
            } else {
                self.failed[id] = (key, why)
            }
            self.changed.send()
        }
    }

    /// A file was added or changed on this device.
    func filesChanged() {
        files = nil
    }

    /// A sync is done: the files may be others now, and what could not be
    /// fetched before is tried again.
    func synced() {
        files = nil
        failed = [:]
        changed.send()
    }
}

/// A picture ready to be kept as a file.
struct ReadyPicture: Sendable {
    let bytes: Data
    /// What kind of picture that is: "image/jpeg".
    let mime: String
    /// How its file's name ends: "jpg".
    let ending: String
}

/// Makes a picture ready to keep: as it is when every device and every
/// browser can show it, and otherwise (the HEIC of an iPhone's camera) as
/// a JPEG of the same size. Nil when the bytes are no picture. Work for a
/// thread that is not the screen's.
func pictureToKeep(_ picture: Data) -> ReadyPicture? {
    let start = [UInt8](picture.prefix(12))
    if start.starts(with: [0xFF, 0xD8, 0xFF]) { return ReadyPicture(bytes: picture, mime: "image/jpeg", ending: "jpg") }
    if start.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) { return ReadyPicture(bytes: picture, mime: "image/png", ending: "png") }
    if start.starts(with: [0x47, 0x49, 0x46, 0x38]) { return ReadyPicture(bytes: picture, mime: "image/gif", ending: "gif") }
    if start.count == 12, start.starts(with: [0x52, 0x49, 0x46, 0x46]), Array(start[8...]) == [0x57, 0x45, 0x42, 0x50] {
        return ReadyPicture(bytes: picture, mime: "image/webp", ending: "webp")
    }
    guard let image = UIImage(data: picture), let jpeg = image.jpegData(compressionQuality: 0.92) else { return nil }
    return ReadyPicture(bytes: jpeg, mime: "image/jpeg", ending: "jpg")
}

/// The picture as the editor shows it: the right way up, and no larger
/// than a screen needs, so that a photo does not fill the memory. Nil when
/// the bytes are no picture this device can read.
func pictureToShow(_ picture: Data) -> UIImage? {
    let options: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: 2048,
    ]
    guard let source = CGImageSourceCreateWithData(picture as CFData, nil),
          let small = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
    return UIImage(cgImage: small)
}

/// Sends and fetches the sealed chunks of a picture, as the files app does
/// a file's (FileLibrary/FileTransfer.swift). The core seals and opens
/// each chunk; only sealed bytes leave the device.
struct PictureChunks {
    let info: SessionInfo

    /// How much is sealed and sent at a time, as the core counts it.
    private static let chunk = 4 * 1024 * 1024

    private struct Manifest: Decodable {
        let size: Int
        let chunks: [String]
    }

    private func transfer(_ hash: String, body: Data? = nil) async throws -> Data {
        try Task.checkCancellation()
        guard hash.utf8.count == 64, hash.allSatisfy({ $0.isHexDigit }),
              let url = credentialURL(info.server + "/v1/objects/" + hash)
        else {
            throw URLError(.cannotDecodeContentData)
        }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData)
        request.httpMethod = body == nil ? "GET" : "POST"
        request.httpBody = body
        request.setValue("Bearer " + info.token, forHTTPHeaderField: "Authorization")
        let (data, response) = try await credentialData(for: request)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 401 { throw URLError(.userAuthenticationRequired) }
        guard (200..<300).contains(status) else {
            throw PictureProblem(text: "The server could not keep or give the picture (HTTP \(status)). Pictures need the server’s file storage.")
        }
        return data
    }

    /// Seals a picture and sends it, chunk by chunk. Gives its manifest,
    /// for the core to keep with the file's entry. `sending` is told each
    /// chunk before it goes, to write it down: one that is sent and ends
    /// up with no file is to be removed from the server again.
    func send(
        _ picture: Data, mime: String, sending: @MainActor @Sendable (String) throws -> Void
    ) async throws -> String {
        let upload = try FileUpload(size: UInt64(picture.count), mime: mime)
        var sent = 0
        while sent < picture.count {
            let count = min(picture.count - sent, Self.chunk)
            let from = picture.startIndex + sent
            let sealed = try upload.push(bytes: picture.subdata(in: from..<(from + count)))
            guard let hash = upload.lastHash() else { throw URLError(.cannotDecodeContentData) }
            try await sending(hash)
            _ = try await transfer(hash, body: sealed)
            sent += count
        }
        return try upload.manifest()
    }

    /// Fetches the picture a manifest names and opens it.
    func fetch(_ manifest: String) async throws -> Data {
        let reader = try FileDownload(manifest: manifest)
        let listed = try JSONDecoder().decode(Manifest.self, from: Data(manifest.utf8))
        guard listed.size <= NotePictureStore.limit else { throw PictureProblem(text: "The picture is too large to show in a note.") }
        var picture = Data()
        for (index, hash) in listed.chunks.enumerated() {
            let sealed = try await transfer(hash)
            picture.append(try reader.read(index: UInt32(index), bytes: sealed))
        }
        guard picture.count == listed.size else { throw URLError(.cannotDecodeContentData) }
        return picture
    }
}

extension NotesModel {
    /// Keeps a picture as a file of the account, attached to the note.
    /// Gives the Markdown that shows it in the note's text.
    func addPicture(_ picture: Data, to note: String) async throws -> String {
        guard let ready = await Task.detached(operation: { pictureToKeep(picture) }).value else {
            throw PictureProblem(text: "That is not a picture this device can read.")
        }
        guard ready.bytes.count <= NotePictureStore.limit else {
            throw PictureProblem(text: "A picture in a note can be 32 MiB at most.")
        }
        // What is sent is written down first, and stored: chunks that end
        // up with no file (the server is full, the connection drops, the
        // app is closed) are on the server all the same, counted toward
        // the account's limit, and only this record lets it be asked to
        // remove them. The books app keeps its photos the same way
        // (`addPhoto` in Books/BooksModel.swift).
        let upload = try replica.beginUpload()
        var kept = false
        defer {
            replica.endUpload(upload: upload, kept: kept)
            if kept {
                stored()
            } else {
                // Asked at once where the server can be: what it kept of this counts toward the account's limit.
                storeQuietly()
                removeLeftPictures()
            }
        }
        let manifest = try await PictureChunks(info: info).send(ready.bytes, mime: ready.mime) { [self] hash in
            try replica.uploadSends(upload: upload, chunk: hash)
            // Not sent unless that is stored: a chunk the server took and
            // this device has no record of could never be asked to be removed.
            do {
                try storeOrThrow()
            } catch {
                throw PictureProblem(text: "Changes cannot be saved on this device (\(words(error))), so the picture was not sent.")
            }
        }
        let stamp = DateFormatter()
        stamp.locale = Locale(identifier: "en_US_POSIX")
        stamp.dateFormat = "yyyy-MM-dd HH.mm.ss"
        let name = "Picture \(stamp.string(from: Date())).\(ready.ending)"
        let data = try JSONSerialization.jsonObject(with: Data(manifest.utf8))
        let fields: [String: Any] = ["folder": false, "parent": "", "name": name, "data": data, "links": [note]]
        let patch = try JSONSerialization.data(withJSONObject: fields)
        let id = try replica.saveFile(id: "", patch: String(decoding: patch, as: UTF8.self), now: now())
        kept = true
        pictures.filesChanged()
        return NotePicture.markdown(id: id, name: name)
    }
}
