class XeroOps < Formula
  desc "Plan projects, track GitHub issues and verify release checks"
  homepage "https://github.com/Xero-Team/xero-ops"
  license "MIT"

  on_macos do
    url "https://github.com/Xero-Team/xero-ops/releases/download/v0.4.0/xero-ops-v0.4.0-macos-arm64.tar.gz"
    version "0.4.0"
    sha256 "743fe50b20de1b94d0b62fca2ef10e55f66acfc765f197b74ee82e4cb59c561f"

    depends_on arch: :arm64
  end

  on_linux do
    url "https://github.com/Xero-Team/xero-ops/releases/download/v0.4.0/xero-ops-v0.4.0-linux-x86_64.tar.gz"
    version "0.4.0"
    sha256 "92b0abea6d3770c7f7be700170f56abc86f640d8928f6a003679075fe8968b40"

    depends_on arch: :x86_64
  end

  def install
    bin.install "xero-ops"
    bin.install_symlink "xero-ops" => "xops"
    pkgshare.install "examples"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/xops --version")
    assert_match "--remember", shell_output("#{bin}/xero-ops login --help")
    (testpath/"plan.md").write("- [ ] Ship a release\n")
    assert_match "Ship a release", shell_output("#{bin}/xops draft plan.md --json")
  end
end
