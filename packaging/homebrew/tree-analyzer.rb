class TreeAnalyzer < Formula
  desc "Fast, safety-focused terminal disk analyzer and cleaner"
  homepage "https://github.com/icekid-code/tree-analyzer"
  url "https://github.com/icekid-code/tree-analyzer/releases/download/v1.0.0/tree-analyzer-linux-x86_64.tar.gz"
  sha256 "REPLACE_SHA256"
  license "MIT"

  def install
    bin.install "tree-analyzer"
  end

  test do
    assert_match "tree-analyzer", shell_output("#{bin}/tree-analyzer --version")
  end
end