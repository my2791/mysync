import MysyncCore
import PhotosUI
import SwiftUI
import UIKit

// A photo of a recipe (the dish, or a page it was read from) is kept as it
// was taken, which is too much to hold on every device: its bytes are
// sealed in chunks that the server keeps, as a file's are, and fetched when
// the photo is looked at. What every device has is the small picture of
// it, in the photo's own entry. The books app keeps its photos the same way
// (Books/BookPhotos.swift); the web app's counterpart is in
// app-web/src/recipes/recipes.js.

/// Why a photo was not added or cannot be shown, in words.
struct PhotoProblem: LocalizedError {
    let text: String

    var errorDescription: String? { text }
}

/// What went wrong with a photo, as a sentence. A server that cannot be
/// reached is said as that: a photo needs it, both ways.
func photoProblem(_ error: Error) -> String {
    if error is URLError {
        return "The server could not be reached. A photo is sent to it when it is added, and fetched from it when it is first opened."
    }
    return sentence(error)
}

/// A picture ready to be kept as a photo.
struct ReadyPhoto: Sendable {
    /// The photo as it is sent.
    let bytes: Data
    /// What kind of picture that is: "image/jpeg".
    let mime: String
    /// The small picture of it, for the grids.
    let thumb: Data
}

/// What kind of picture the bytes are, by how they begin; nil for none
/// that is known here.
func photoKind(of picture: Data) -> String? {
    let start = [UInt8](picture.prefix(12))
    if start.starts(with: [0xFF, 0xD8, 0xFF]) { return "image/jpeg" }
    if start.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) { return "image/png" }
    if start.starts(with: [0x47, 0x49, 0x46, 0x38]) { return "image/gif" }
    if start.count == 12, start.starts(with: [0x52, 0x49, 0x46, 0x46]), Array(start[8...]) == [0x57, 0x45, 0x42, 0x50] {
        return "image/webp"
    }
    return nil
}

/// Makes a picture ready to keep: with the small picture of it, and as it
/// is when every device and every browser can show it. What only some can
/// (the HEIC of an iPhone's camera) is kept as a JPEG of the same size,
/// so that the photo also shows in the web app. Nil when the bytes are no
/// picture. Work for a thread that is not the screen's.
func photoToKeep(from picture: Data) -> ReadyPhoto? {
    guard let thumb = smallPicture(from: picture, side: bookThumbSide(), limit: bookThumbLimit()) else { return nil }
    if let mime = photoKind(of: picture) {
        return ReadyPhoto(bytes: picture, mime: mime, thumb: thumb)
    }
    guard let image = UIImage(data: picture), let jpeg = image.jpegData(compressionQuality: 0.92) else { return nil }
    return ReadyPhoto(bytes: jpeg, mime: "image/jpeg", thumb: thumb)
}

/// What a photo's manifest says of its chunks. The key in it is the
/// core's to read.
private struct PhotoManifest: Decodable {
    let size: Int
    let chunks: [String]
}

/// Sends and fetches the sealed chunks of a photo, as the files app does
/// a file's (FileLibrary/FileTransfer.swift). The core seals and opens
/// each chunk; only sealed bytes leave the device.
struct PhotoChunks {
    let info: SessionInfo

    /// How much of a photo is sealed and sent at a time, as the core counts it.
    private static let chunk = 4 * 1024 * 1024

    /// Where fetched chunks are kept, sealed as the server has them, so
    /// that a photo that was opened once shows again without the server.
    /// The system may clear it when the device runs out of room.
    private static var folder: URL? {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("photo-chunks", isDirectory: true)
    }

    private static func kept(_ hash: String) -> URL? {
        guard hash.utf8.count == 64, hash.allSatisfy({ $0.isHexDigit }) else { return nil }
        return folder?.appendingPathComponent(hash)
    }

    /// Drops every chunk kept on this device: the account is signed out.
    static func forgetAll() {
        if let folder { try? FileManager.default.removeItem(at: folder) }
    }

    /// Drops the chunks kept of one photo, which is deleted.
    static func forget(_ manifest: String) {
        guard let listed = try? JSONDecoder().decode(PhotoManifest.self, from: Data(manifest.utf8)) else { return }
        for hash in listed.chunks {
            if let url = kept(hash) { try? FileManager.default.removeItem(at: url) }
        }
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
            throw PhotoProblem(text: "The server could not keep or give the photo (HTTP \(status)). Photos need the server’s file storage.")
        }
        return data
    }

    /// Seals a photo and sends it, chunk by chunk. Gives its manifest, for
    /// the core to keep with the photo's entry. `sending` is told each
    /// chunk before it goes, to write it down: one that is sent and ends
    /// up with no photo is to be removed from the server again.
    func send(
        _ photo: Data, mime: String, sending: @MainActor @Sendable (String) throws -> Void
    ) async throws -> String {
        let upload = try FileUpload(size: UInt64(photo.count), mime: mime)
        var sent = 0
        while sent < photo.count {
            let count = min(photo.count - sent, Self.chunk)
            let from = photo.startIndex + sent
            let sealed = try upload.push(bytes: photo.subdata(in: from..<(from + count)))
            guard let hash = upload.lastHash() else { throw URLError(.cannotDecodeContentData) }
            try await sending(hash)
            _ = try await transfer(hash, body: sealed)
            sent += count
        }
        return try upload.manifest()
    }

    /// Fetches the photo a manifest names and opens it: each chunk from
    /// this device if it was fetched before, else from the server.
    func fetch(_ manifest: String) async throws -> Data {
        let reader = try FileDownload(manifest: manifest)
        let listed = try JSONDecoder().decode(PhotoManifest.self, from: Data(manifest.utf8))
        var photo = Data()
        for (index, hash) in listed.chunks.enumerated() {
            let place = Self.kept(hash)
            if let place, let sealed = try? Data(contentsOf: place),
               let plain = try? reader.read(index: UInt32(index), bytes: sealed) {
                photo.append(plain)
                continue
            }
            let sealed = try await transfer(hash)
            photo.append(try reader.read(index: UInt32(index), bytes: sealed))
            if let place {
                try? FileManager.default.createDirectory(at: place.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? sealed.write(to: place, options: .atomic)
            }
        }
        guard photo.count == listed.size else { throw URLError(.cannotDecodeContentData) }
        return photo
    }
}

// ------------------------------------------------------------------- views

/// The small picture of a photo, square, or a plain mark where it cannot be read.
struct PhotoThumb: View {
    let image: UIImage?

    var body: some View {
        Color.mysync.opacity(0.12)
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                if let image {
                    Image(uiImage: image).resizable().scaledToFill()
                } else {
                    Image(systemName: "photo").foregroundStyle(.secondary)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 6))
    }
}

/// The photos that are looked at, and which of them first. (A sheet wants
/// something with an id.)
struct PhotoViewing: Identifiable {
    let photos: [String]
    let at: Int

    var id: String { "\(at) \(photos.joined(separator: " "))" }
}

/// The photos of one recipe in a grid, each opening the photo itself. A
/// page the recipe was read from says that it is one.
struct PhotoGrid: View {
    @ObservedObject var recipes: RecipesModel
    let photos: [RecipePhoto]
    let open: (Int) -> Void

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 84), spacing: 8)], spacing: 8) {
            ForEach(Array(photos.enumerated()), id: \.element.id) { at, photo in
                Button {
                    open(at)
                } label: {
                    PhotoThumb(image: recipes.thumb(of: photo))
                        .overlay(alignment: .bottomLeading) {
                            if photo.role == .page { PageBadge() }
                        }
                }
                // Each its own to tap, in a row of a list.
                .buttonStyle(.borderless)
                .accessibilityLabel("\(photo.role == .page ? "Page" : "Photo") \(at + 1) of \(photos.count)")
            }
        }
        .padding(.vertical, 4)
    }
}

/// Marks the photo of a page a recipe was read from.
private struct PageBadge: View {
    var body: some View {
        Text("Page")
            .font(.caption2.weight(.semibold))
            .padding(.horizontal, 5)
            .padding(.vertical, 2)
            .foregroundStyle(.white)
            .background(Color.black.opacity(0.55), in: RoundedRectangle(cornerRadius: 4))
            .padding(4)
    }
}

/// Every photo of every recipe in one grid, the newest first. A photo opens
/// large; the name under it leads to its recipe.
struct RecipePhotosView: View {
    @ObservedObject var recipes: RecipesModel
    /// Opens another place on top: the recipe of a photo.
    let show: (Place) -> Void

    @State private var viewing: PhotoViewing?

    var body: some View {
        // Read at every change, so that a sync shows at once.
        let photos = recipes.photos
        ScrollView {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 104), spacing: 10)], spacing: 14) {
                ForEach(Array(photos.enumerated()), id: \.element.id) { at, photo in
                    VStack(alignment: .leading, spacing: 4) {
                        Button {
                            viewing = PhotoViewing(photos: photos.map(\.id), at: at)
                        } label: {
                            PhotoThumb(image: recipes.thumb(of: photo))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Photo of \(photo.recipeTitle)")
                        Button {
                            show(.recipe(photo.recipe))
                        } label: {
                            Text(photo.recipeTitle).font(.caption).lineLimit(1)
                        }
                        .accessibilityHint("Opens the recipe")
                    }
                }
            }
            .padding()
        }
        .overlay {
            if !photos.isEmpty {
                EmptyView()
            } else if recipes.fetching {
                ProgressView("Fetching your recipes…")
            } else {
                EmptyState(systemImage: "photo.on.rectangle", title: "No photos yet.", hint: "Add one on its recipe’s screen. The photos a recipe is read from are kept with it.")
            }
        }
        .navigationTitle("Photos")
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) { RecipesStatus(recipes: recipes) }
        .animation(.default, value: recipes.said ?? recipes.status)
        .sheet(item: $viewing) { viewing in
            PhotoViewer(recipes: recipes, ids: viewing.photos, start: viewing.at) { recipe in show(.recipe(recipe)) }
        }
    }
}

/// Photos to look at, large, one at a time: swiped through, pinched
/// larger, made the picture its recipe shows, and deleted. Each is fetched
/// when it comes on the screen.
struct PhotoViewer: View {
    @ObservedObject var recipes: RecipesModel
    /// The photos it was opened on, in their order.
    let ids: [String]
    /// Which of them is shown first.
    let start: Int
    /// Leads to the recipe of a photo: where photos of more than one recipe are looked at.
    var showRecipe: ((String) -> Void)?

    /// The photo on the screen, by its id; empty until the first is.
    @State private var current = ""
    @State private var confirming = false
    /// The photo a deletion is being asked about: the one that was on the
    /// screen when Delete was tapped, whatever is on it by the answer.
    @State private var asked: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        // Those that are still there: one may be deleted, here or on another device.
        let known = Dictionary(recipes.photos.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let here = ids.compactMap { known[$0] }
        let at = here.firstIndex { $0.id == current }
        NavigationStack {
            TabView(selection: $current) {
                ForEach(here, id: \.id) { photo in
                    PhotoPage(recipes: recipes, photo: photo).tag(photo.id)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            .background(Color.black.opacity(0.92))
            .navigationTitle(at.map { "\($0 + 1) of \(here.count)" } ?? "")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button(role: .destructive) {
                        asked = current
                        confirming = true
                    } label: {
                        Label("Delete", systemImage: "trash")
                    }
                    .disabled(at == nil)
                }
                ToolbarItemGroup(placement: .bottomBar) {
                    if let at {
                        // The picture a recipe shows in the lists and on its own screen is one of its photos.
                        if recipes.recipe(here[at].recipe)?.picture == here[at].id {
                            Label("Shown for the recipe", systemImage: "checkmark.circle")
                                .labelStyle(.titleAndIcon)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        } else {
                            Button {
                                recipes.setPicture(of: here[at].recipe, to: here[at].id)
                                recipes.say("Shown for the recipe.")
                            } label: {
                                Label("Show for the recipe", systemImage: "star").labelStyle(.titleAndIcon)
                            }
                        }
                        if let showRecipe {
                            Spacer()
                            Button {
                                let recipe = here[at].recipe
                                dismiss()
                                showRecipe(recipe)
                            } label: {
                                Label(here[at].recipeTitle, systemImage: "fork.knife").labelStyle(.titleAndIcon)
                            }
                        }
                    }
                }
            }
            .confirmationDialog("Delete this photo for good?", isPresented: $confirming, titleVisibility: .visible) {
                // The one that was asked about, by its id: never the one that is shown now.
                Button("Delete photo", role: .destructive) { deleteAsked() }
            } message: {
                Text("A photo does not go to the bin. This cannot be undone.")
            }
        }
        .onAppear {
            if current.isEmpty, !ids.isEmpty { current = ids[min(max(start, 0), ids.count - 1)] }
        }
        .onChange(of: here.map(\.id)) { left in
            // The photo that was asked about went, deleted on another
            // device: the question goes with it, and deletes nothing.
            if let gone = asked, !left.contains(gone) {
                asked = nil
                confirming = false
            }
            // The one on the screen went: the next takes its place, or the last; with none left there is nothing to show.
            if left.isEmpty {
                dismiss()
            } else if !left.contains(current) {
                let was = ids.firstIndex(of: current) ?? 0
                current = ids[was...].first { left.contains($0) } ?? left[left.count - 1]
            }
        }
    }

    /// Deletes the photo that was asked about, if it is still there.
    private func deleteAsked() {
        guard let id = asked else { return }
        asked = nil
        guard recipes.photos.contains(where: { $0.id == id }) else { return }
        recipes.deletePhoto(id)
        recipes.say("Photo deleted.")
    }
}

/// One photo in the viewer. Until it is fetched, and when it cannot be,
/// its small picture stands in.
private struct PhotoPage: View {
    @ObservedObject var recipes: RecipesModel
    let photo: RecipePhoto

    @State private var image: UIImage?
    @State private var problem: String?
    /// Counts the tries: another one fetches again.
    @State private var attempt = 0

    var body: some View {
        ZStack {
            if let image {
                ZoomableImage(image: image)
            } else {
                VStack(spacing: 14) {
                    if let small = recipes.thumb(of: photo) {
                        Image(uiImage: small)
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: 220, maxHeight: 220)
                            .clipShape(RoundedRectangle(cornerRadius: 6))
                    }
                    if let problem {
                        Text(problem).font(.footnote).multilineTextAlignment(.center)
                        Button("Try again") {
                            self.problem = nil
                            attempt += 1
                        }
                        .buttonStyle(.bordered)
                    } else {
                        ProgressView()
                        Text("Fetching the photo (\(weight))…").font(.footnote)
                    }
                }
                .foregroundStyle(.white)
                .tint(.white)
                .padding()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: attempt) { await fetch() }
    }

    /// "3.4 MB", "640 KB".
    private var weight: String {
        ByteCountFormatter.string(fromByteCount: Int64(photo.size), countStyle: .file)
    }

    private func fetch() async {
        guard image == nil else { return }
        do {
            let data = try await recipes.photo(photo.id)
            if let opened = UIImage(data: data) {
                image = opened
            } else {
                problem = "This device cannot show this kind of picture."
            }
        } catch {
            // Swiped away before it came: it is fetched again when it is back.
            if !Task.isCancelled { problem = photoProblem(error) }
        }
    }
}

/// A picture that can be pinched larger and moved about, as in Photos.
private struct ZoomableImage: UIViewRepresentable {
    let image: UIImage

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UIScrollView {
        let scroll = UIScrollView()
        scroll.minimumZoomScale = 1
        scroll.maximumZoomScale = 6
        scroll.showsVerticalScrollIndicator = false
        scroll.showsHorizontalScrollIndicator = false
        scroll.delegate = context.coordinator
        let picture = UIImageView(image: image)
        picture.contentMode = .scaleAspectFit
        picture.frame = scroll.bounds
        picture.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        scroll.addSubview(picture)
        context.coordinator.picture = picture
        return scroll
    }

    func updateUIView(_ scroll: UIScrollView, context: Context) {
        context.coordinator.picture?.image = image
    }

    final class Coordinator: NSObject, UIScrollViewDelegate {
        var picture: UIImageView?

        func viewForZooming(in scrollView: UIScrollView) -> UIView? { picture }
    }
}

/// The camera, to take one picture with. It asks for the camera the first
/// time; without it there is nothing to take.
struct CameraView: UIViewControllerRepresentable {
    /// The picture that was taken; nil when none was.
    let taken: (UIImage?) -> Void

    /// Whether this device has a camera to take a picture with.
    static var available: Bool { UIImagePickerController.isSourceTypeAvailable(.camera) }

    func makeCoordinator() -> Coordinator { Coordinator(taken: taken) }

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ picker: UIImagePickerController, context: Context) {}

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let taken: (UIImage?) -> Void

        init(taken: @escaping (UIImage?) -> Void) {
            self.taken = taken
        }

        func imagePickerController(
            _ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
        ) {
            taken(info[.originalImage] as? UIImage)
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
            taken(nil)
        }
    }
}
