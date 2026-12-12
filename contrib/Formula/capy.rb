class Capy < Formula
  desc "The dashcam for your Mac. Loop-recorded locally, 7-day auto-wipe, ready for any AI"
  homepage "https://github.com/tajpure/Capy"
  version "0.1.0"
  license "GPL-3.0-only"

  depends_on :macos
  depends_on arch: :arm64

  url "https://github.com/tajpure/Capy/releases/download/v#{version}/capy-v#{version}-aarch64-apple-darwin.tar.gz"
  sha256 "REPLACE_WITH_RELEASE_SHA256"

  def install
    bin.install "capy", "capyd"
  end

  def caveats
    <<~EOS
      To configure MCP for Claude / Codex / Antigravity / Cursor and start Capy:
        capy init
        capy start --request-permissions

      Or manage the background daemon via Homebrew services:
        brew services start capy
    EOS
  end

  service do
    run [opt_bin/"capyd"]
    keep_alive true
    process_type :background
    log_path var/"log/capyd.log"
    error_log_path var/"log/capyd.log"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/capy --version")
  end
end
