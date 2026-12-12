import MysyncCore
import SwiftUI

/// Signing in, or making an account. Both apps show it; signing in to one
/// signs the other in too, because they share the session in the Keychain.
struct SignInView: View {
    /// The app's symbol, its name and what it says about itself.
    let systemImage: String
    let name: String
    let tagline: String
    /// Why the remembered session could not be used, if it could not.
    let problem: String
    /// The account last used here, to fill in the form.
    let lastServer: String
    let lastUsername: String
    let signedIn: (SessionInfo) throws -> Void

    @State private var server = ""
    @State private var username = ""
    @State private var password = ""
    @State private var again = ""
    @State private var code = ""
    /// Whether the server takes new accounts; the offer shows only then.
    @State private var registrationIsOpen = false
    @State private var registering = false
    @State private var askForCode = false
    @State private var busy = false
    @State private var message = ""
    @FocusState private var codeFocused: Bool

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    VStack(spacing: 8) {
                        Image(systemName: systemImage)
                            .font(.system(size: 52))
                            .foregroundStyle(Color.mysync)
                        Text(name).font(.largeTitle.bold())
                        Text(tagline)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 12)
                    .listRowBackground(Color.clear)
                }
                Section {
                    TextField("Server", text: $server, prompt: Text("sync.example.org"))
                        .keyboardType(.URL)
                        .textContentType(.URL)
                    TextField("Username", text: $username)
                        .textContentType(.username)
                    SecureField("Password", text: $password)
                        .textContentType(registering ? .newPassword : .password)
                    if registering {
                        SecureField("Repeat password", text: $again)
                            .textContentType(.newPassword)
                    }
                    if askForCode && !registering {
                        TextField("Code from your authenticator app", text: $code)
                            .keyboardType(.numberPad)
                            .textContentType(.oneTimeCode)
                            .focused($codeFocused)
                    }
                } footer: {
                    VStack(alignment: .leading, spacing: 8) {
                        if registering {
                            Text("Your password encrypts everything you keep in the mysync apps on this device before it is sent. Nobody can reset it for you: if you forget it, none of it can be recovered.")
                        }
                        let said = message.isEmpty ? problem : message
                        if !said.isEmpty { Text(said).foregroundStyle(.primary) }
                    }
                }
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .onSubmit { if !busy && ready { signIn() } }

                Section {
                    Button(action: signIn) {
                        HStack {
                            if busy { ProgressView().tint(.white) }
                            Text(registering ? "Create account" : "Sign in").fontWeight(.semibold)
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(busy || !ready)
                    .listRowInsets(EdgeInsets())
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                    if registrationIsOpen {
                        Button(registering ? "I already have an account" : "Create an account") {
                            withAnimation { registering.toggle() }
                            message = ""
                        }
                        .font(.subheadline)
                        .frame(maxWidth: .infinity)
                        .listRowBackground(Color.clear)
                        .disabled(busy)
                    }
                }
            }
            // On a wide screen the form keeps the width of a sheet of paper.
            .frame(maxWidth: 520)
            .frame(maxWidth: .infinity)
            .background(Color(.systemGroupedBackground).ignoresSafeArea())
            .navigationBarHidden(true)
            .onAppear {
                if server.isEmpty { (server, username) = (lastServer, lastUsername) }
            }
            // Offer to create an account only where the server accepts one.
            .task(id: server) {
                // Not at every letter of the address.
                try? await Task.sleep(nanoseconds: 600_000_000)
                if Task.isCancelled || server.isEmpty { return }
                let open = registrationOpen(response: await send(registrationRequest(server: server)))
                if Task.isCancelled { return }
                withAnimation {
                    registrationIsOpen = open
                    if !open { registering = false }
                }
            }
        }
    }

    private var ready: Bool {
        !server.isEmpty && !username.isEmpty && !password.isEmpty && (!registering || !again.isEmpty)
    }

    private func signIn() {
        // What a password must be is the core's to say.
        if registering, let problem = newPasswordProblem(password: password, repeat: again) {
            message = problem
            return
        }
        busy = true
        message = registering ? "Creating your keys…" : "Signing in…"
        let (server, username, password, code, registering) = (server, username, password, registering ? "" : code, registering)
        Task {
            defer { busy = false }
            do {
                // Stretching the password takes a second or two: not on the main thread.
                let info = try await Task.detached {
                    if registering {
                        // Signing in comes after, as on any other device.
                        try check(response: await send(try registerRequest(server: server, username: username, password: password)))
                    }
                    let steps = SignIn(server: serverUrl(text: server), username: username, device: deviceName)
                    let params = await send(steps.paramsRequest())
                    let login = await send(try steps.loginRequest(password: password, code: code, params: params))
                    return try steps.session(login: login)
                }.value
                try signedIn(info)
            } catch let MysyncError.Failed(_, _, _, codeRequired, wrongCode) where codeRequired || wrongCode {
                // The password was right; what is missing is the second step.
                askForCode = true
                self.code = ""
                codeFocused = true
                message = wrongCode ? "That code is not right, or was used already. Wait for the next one." : "Enter the code from your authenticator app."
            } catch let MysyncError.Failed(status, text, _, _, _) {
                askForCode = false
                message = status == 401 ? "Wrong username or password." : text
            } catch {
                message = error.localizedDescription
            }
        }
    }
}

/// What the account's list of sign-ins calls this device: "iPhone" or
/// "iPad". The mysync apps on it share one sign-in, so no app is named.
var deviceName: String {
    switch UIDevice.current.userInterfaceIdiom {
    case .pad: return "iPad"
    case .mac: return "Mac"
    default: return "iPhone"
    }
}

/// An error in words fit to show; the core's own are already that.
func words(_ error: Error) -> String {
    if case let MysyncError.Failed(_, message, _, _, _) = error { return message }
    return error.localizedDescription
}
