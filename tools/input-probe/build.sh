#!/usr/bin/env bash
# Builds an unsigned InputProbe.ipa with SwiftPM alone; xtool signs it at install time.
# xtool 1.26 refuses to `dev build` with the older slim Darwin SDK installed here, so this does
# the same packaging: a stub executable around the library product, plus the Info.plist.
# The default swiftbuild engine cannot find the iphoneos platform here, hence --build-system native.
# Run in a native WSL folder: ./build.sh  ->  xtool/InputProbe.ipa
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
name=InputProbe
id=$(sed -n 's/^bundleID: *//p' xtool.yml)
b=xtool/builder
mkdir -p "$b/Sources/$name-App"
: > "$b/Sources/$name-App/stub.c"
cat > "$b/Package.swift" <<P
// swift-tools-version: 6.0
import PackageDescription
let package = Package(
    name: "$name-Builder",
    platforms: [.iOS("17.0")],
    dependencies: [.package(name: "RootPackage", path: "../..")],
    targets: [
        .executableTarget(
            name: "$name-App",
            dependencies: [.product(name: "$name", package: "RootPackage")],
            linkerSettings: [.unsafeFlags(["-Xlinker", "-rpath", "-Xlinker", "@executable_path/Frameworks"])]
        )
    ]
)
P
flags=(--package-path "$b" --scratch-path .build --build-system native --swift-sdk arm64-apple-ios -c release)
swift build "${flags[@]}" --product "$name-App"
bin=$(swift build "${flags[@]}" --show-bin-path)
app=xtool/Payload/$name.app
rm -rf xtool/Payload "xtool/$name.ipa"
mkdir -p "$app"
cp "$bin/$name-App" "$app/$name"
python3 - "$app/Info.plist" "$name" "$id" <<'P'
import plistlib, sys
out, name, bundle = sys.argv[1:]
with open("Info.plist", "rb") as f:
    d = plistlib.load(f)
d.update({
    "CFBundleDevelopmentRegion": "en", "CFBundleExecutable": name, "CFBundleIdentifier": bundle,
    "CFBundleInfoDictionaryVersion": "6.0", "CFBundleName": name, "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": "1.0.0", "CFBundleVersion": "1", "LSRequiresIPhoneOS": True,
    "CFBundleSupportedPlatforms": ["iPhoneOS"], "MinimumOSVersion": "17.0",
    "UIDeviceFamily": [1, 2], "UIRequiredDeviceCapabilities": ["arm64"],
})
with open(out, "wb") as f:
    plistlib.dump(d, f)
P
(cd xtool && zip -qr "$name.ipa" Payload)
ls -l "xtool/$name.ipa"
