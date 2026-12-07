import SwiftUI

@main
struct TuneuxXApp: App {
    @StateObject private var model = PlayerModel()

    var body: some Scene {
        WindowGroup {
            ContentView(model: model)
        }
    }
}
