# The Homebrew cask for lifefs. `scripts/release/publish.sh cask` and the Release workflow fill
# the three @...@ names and write the file to Casks/lifefs.rb in the tap.
cask "lifefs" do
  version "@VERSION@"
  sha256 "@DMG_SHA256@"

  url "https://github.com/@RELEASE_REPOSITORY@/releases/download/v#{version}/lifefs_#{version}_aarch64.dmg"
  name "lifefs"
  desc "Personal context store for meetings, chat, mail and calendars"
  homepage "https://github.com/@RELEASE_REPOSITORY@"

  livecheck do
    url :url
    strategy :github_latest
  end

  # The app updates itself, so `brew upgrade` leaves it alone unless --greedy is passed.
  auto_updates true
  depends_on arch: :arm64
  depends_on macos: ">= :sequoia"

  app "lifefs.app"

  # The certificate is not from Apple. Without this, the first open shows "Apple could not verify".
  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/lifefs.app"]
  end

  uninstall quit: "app.lifefs.desktop"

  # ~/Library/Application Support/app.lifefs.desktop is absent on purpose: it holds the database,
  # the recordings and the settings, and nothing can recreate them.
  zap trash: [
    "~/Library/Caches/app.lifefs.desktop",
    "~/Library/WebKit/app.lifefs.desktop",
  ]
end
