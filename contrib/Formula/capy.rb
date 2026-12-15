class Capy < Formula
  desc "Local cross-window context sharing tool for macOS"
  homepage "https://github.com/tajpure/Capy"
  version "0.4.0"
  license "GPL-3.0-only"

  depends_on macos: :sonoma
  depends_on arch: :arm64

  url "https://github.com/tajpure/Capy/releases/download/v#{version}/capy-v#{version}-aarch64-apple-darwin.tar.gz"
  sha256 "REPLACE_WITH_RELEASE_SHA256"

  def install
    bin.install "capy", "capyd"
    libexec.install "Capy.app" if File.directory?("Capy.app")
    libexec.install "CapydMenu.app" if File.directory?("CapydMenu.app")
    libexec.install "CapyShuttle.app" if File.directory?("CapyShuttle.app")
    pkgshare.install "skills" if File.directory?("skills")
  end

  def caveats
    <<~EOS
      Run first-time setup to review privacy rules, grant macOS permissions,
      start capture, and connect your AI clients (Claude / Codex / Cursor / Antigravity):
        capy setup

      Useful commands:
        capy status          Check capture status, storage and privacy summary
        capy resume          Recall what you were just looking at
        brew upgrade capy    Upgrade Capy via Homebrew
        capy uninstall       Disconnect AI clients and stop capture

      Or manage the background daemon via Homebrew services:
        brew services start capy
    EOS
  end

  service do
    run [opt_libexec/"Capy.app/Contents/MacOS/capyd"]
    keep_alive true
    process_type :background
    log_path var/"log/capyd.log"
    error_log_path var/"log/capyd.log"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/capy --version")
    assert_match "Privacy & Data", shell_output("#{bin}/capy --help")
  end
end
