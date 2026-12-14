class Capy < Formula
  desc "Local cross-window context sharing tool for macOS"
  homepage "https://github.com/tajpure/Capy"
  version "0.2.0"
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
  end

  def caveats
    <<~EOS
      Start Capy (first run auto-initializes the encrypted DB), then grant MCP access
      to the AI clients you choose (Claude / Codex / Antigravity / Cursor):
        capy start --request-permissions
        capy grant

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
  end
end
