#!/bin/sh
# Makes the macOS app for the viewer: PsConnector.app with the app icon, the local network permission text
# and a launcher that starts the viewer with the login shell's PATH (so macros find python3, uv etc.).
#
#   scripts/macos-app.sh                 # development: ~/Desktop/PsConnector.app runs this repository's
#   scripts/macos-app.sh /Applications   #   release build (a later `cargo build --release` is picked up,
#                                        #   macros come from this repository's macros folder)
#   scripts/macos-app.sh --copy .working/app/new
#                                        # development, when macOS blocks the local network for the first
#                                        #   form: the release build is copied into the app (a later build
#                                        #   is not picked up); set the macros folder in Settings → Folders
#   scripts/macos-app.sh --release target/aarch64-apple-darwin/release/psconnector-view dist
#                                        # release: the viewer is copied into the app, which then uses the
#                                        #   macros folder next to PsConnector.app
#
# The app is signed ad hoc (free, no developer account); a downloaded copy still needs "Open Anyway" once
# (System Settings → Privacy & Security) or `xattr -dr com.apple.quarantine PsConnector.app`.
# Logs go to ~/Library/Logs/psconnector-view.log; the run before keeps its log as psconnector-view.prev.log.
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)

if [ "${1:-}" = "--release" ]; then
    bin=${2:?usage: macos-app.sh --release <psconnector-view binary> <folder>}
    dest=${3:?usage: macos-app.sh --release <psconnector-view binary> <folder>}
elif [ "${1:-}" = "--copy" ]; then
    bin="$repo/target/release/psconnector-view"
    dest=${2:?usage: macos-app.sh --copy <folder>}
    cargo build --release -p psconnector-view --manifest-path "$repo/Cargo.toml"
else
    bin=""
    dest=${1:-"$HOME/Desktop"}
    cargo build --release -p psconnector-view --manifest-path "$repo/Cargo.toml"
fi
app="$dest/PsConnector.app"
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml")

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$repo/crates/psconnector-view/assets/icon.icns" "$app/Contents/Resources/PsConnector.icns"

# Declared as a game, so macOS can turn Game Mode on in full screen (LSSupportsGameMode: macOS 26 and later;
# GCSupportsGameMode: before).
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDisplayName</key>
	<string>PsConnector</string>
	<key>CFBundleExecutable</key>
	<string>PsConnector</string>
	<key>CFBundleIconFile</key>
	<string>PsConnector</string>
	<key>CFBundleIdentifier</key>
	<string>local.psconnector.view</string>
	<key>CFBundleName</key>
	<string>PsConnector</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$version</string>
	<key>GCSupportsGameMode</key>
	<true/>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.games</string>
	<key>LSSupportsGameMode</key>
	<true/>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSLocalNetworkUsageDescription</key>
	<string>Connects to the PS5 on this network.</string>
</dict>
</plist>
PLIST

# Finder starts apps with a bare PATH; the launcher takes the login shell's so macros find python3, uv etc.
# No address is passed: the viewer searches the network and lists the consoles.
if [ -n "$bin" ]; then
    cp "$bin" "$app/Contents/MacOS/psconnector-view"
    target='"${0:A:h}/psconnector-view"'
else
    target="\"$repo/target/release/psconnector-view\""
fi
cat > "$app/Contents/MacOS/PsConnector" <<LAUNCHER
#!/bin/zsh
export PATH="\$(/bin/zsh -lc 'print -r -- \$PATH' 2>/dev/null || echo /usr/bin:/bin)"
log="\$HOME/Library/Logs/psconnector-view.log"
[ -f "\$log" ] && mv -f "\$log" "\${log:r}.prev.log"
exec $target "\$@" >"\$log" 2>&1
LAUNCHER
chmod +x "$app/Contents/MacOS/PsConnector"

if [ -n "$bin" ]; then
    if [ "${1:-}" = "--copy" ]; then
        # macOS also tells programs apart by the UUID the linker gave them. The copy shares it with the build in
        # target/release: once that one had the local network permission, the app was blocked without a question.
        # So the copy gets its own (LC_UUID, load command 0x1b, with the bits of its first byte turned over).
        perl -e '
            open(my $f, "+<:raw", $ARGV[0]) or die "$ARGV[0]: $!";
            read($f, my $head, 32);
            unpack("V", $head) == 0xfeedfacf or die "not a 64-bit Mach-O file";
            my $at = 32;
            for (1 .. unpack("x16 V", $head)) {
                seek($f, $at, 0); read($f, my $command, 9);
                my ($kind, $size, $first) = unpack("V V C", $command);
                if ($kind == 0x1b) { seek($f, $at + 8, 0); print $f chr($first ^ 0xff); close($f) or die $!; exit 0 }
                $at += $size;
            }
            die "no LC_UUID";
        ' "$app/Contents/MacOS/psconnector-view"
    fi
    # The viewer is the process that uses the network, and macOS keeps the local network permission by the name it
    # is signed with. Signed without one it gets a new name with every build, and is blocked again.
    # The entitlement lets AI Chat's guests run on the processor itself.
    codesign --force --sign - --identifier local.psconnector.view \
        --entitlements "$repo/scripts/psconnector.entitlements" "$app/Contents/MacOS/psconnector-view"
    codesign --force --sign - "$app"
fi

# Finder caches icons: touching the bundle makes it read the new one
touch "$app"
echo "made $app"
