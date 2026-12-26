// mosaic-iccore: a read-only ImageCaptureCore probe.
//
// It only watches ICDeviceBrowser. It never opens a session on a device, so it has no way to
// import, delete, or change anything on a connected iPhone or camera.

import Foundation
import ImageCaptureCore

struct CameraDevice: Encodable {
    let id: String
    let name: String
    let productKind: String
    let transport: String
    let serialNumber: String?
    let usbVendorId: Int?
    let usbProductId: Int?
    let isApple: Bool
    let isLocked: Bool
    let readOnly = true
}

struct DeviceList: Encodable {
    let ok = true
    let count: Int
    let devices: [CameraDevice]
}

struct Health: Encodable {
    let ok: Bool
    let framework = "ImageCaptureCore"
    let frameworkVersion: String
    let arch: String
    let nativeAppleSilicon: Bool
    let osVersion: String
    let readOnly = true
}

struct Failure: Encodable {
    let ok = false
    let error: String
}

final class CameraScanner: NSObject, ICDeviceBrowserDelegate {
    private let browser = ICDeviceBrowser()
    private var cameras: [ICCameraDevice] = []
    private var lastChange = Date()
    private var enumerated = false

    /// Returns once the initial enumeration has settled, or when `timeout` elapses.
    func scan(timeout: TimeInterval) -> [ICCameraDevice] {
        let mask = ICDeviceTypeMask.camera.rawValue | ICDeviceLocationTypeMask.local.rawValue
        if let cameraMask = ICDeviceTypeMask(rawValue: mask) {
            browser.browsedDeviceTypeMask = cameraMask
        }
        browser.delegate = self
        browser.start()
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            RunLoop.main.run(mode: .default, before: Date().addingTimeInterval(0.05))
            // Phones are announced shortly after the enumeration callback, so wait for a quiet moment.
            if enumerated, Date().timeIntervalSince(lastChange) > 0.75 { break }
        }
        browser.stop()
        browser.delegate = nil
        return cameras
    }

    func deviceBrowser(_ browser: ICDeviceBrowser, didAdd device: ICDevice, moreComing: Bool) {
        lastChange = Date()
        if let camera = device as? ICCameraDevice, !cameras.contains(where: { $0 === camera }) {
            cameras.append(camera)
        }
    }

    func deviceBrowser(_ browser: ICDeviceBrowser, didRemove device: ICDevice, moreGoing: Bool) {
        lastChange = Date()
        cameras.removeAll { $0 === device }
    }

    func deviceBrowserDidEnumerateLocalDevices(_ browser: ICDeviceBrowser) {
        lastChange = Date()
        enumerated = true
    }
}

func describe(_ camera: ICCameraDevice) -> CameraDevice {
    let appleVendorId = 0x05AC
    return CameraDevice(
        id: camera.persistentIDString ?? camera.uuidString ?? camera.serialNumberString ?? "unknown",
        name: camera.name ?? "Camera",
        productKind: camera.productKind ?? "Camera",
        transport: camera.transportType ?? "unknown",
        serialNumber: camera.serialNumberString,
        usbVendorId: camera.usbVendorID == 0 ? nil : Int(camera.usbVendorID),
        usbProductId: camera.usbProductID == 0 ? nil : Int(camera.usbProductID),
        isApple: Int(camera.usbVendorID) == appleVendorId,
        isLocked: camera.isAccessRestrictedAppleDevice
    )
}

func sysctlFlag(_ name: String) -> Bool {
    var value: Int32 = 0
    var size = MemoryLayout<Int32>.size
    return sysctlbyname(name, &value, &size, nil, 0) == 0 && value == 1
}

func health() -> Health {
    let bundle = Bundle(for: ICDeviceBrowser.self)
    #if arch(arm64)
    let arch = "arm64"
    #else
    let arch = "x86_64"
    #endif
    let version = ProcessInfo.processInfo.operatingSystemVersion
    return Health(
        ok: bundle.bundleIdentifier == "com.apple.ImageCaptureCore",
        frameworkVersion: bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "unknown",
        arch: arch,
        nativeAppleSilicon: arch == "arm64" && !sysctlFlag("sysctl.proc_translated"),
        osVersion: "macOS \(version.majorVersion).\(version.minorVersion).\(version.patchVersion)"
    )
}

func emit<Value: Encodable>(_ value: Value) {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
    let data = (try? encoder.encode(value)) ?? Data(#"{"ok":false,"error":"encoding failed"}"#.utf8)
    FileHandle.standardOutput.write(data + Data("\n".utf8))
}

let arguments = Array(CommandLine.arguments.dropFirst())
switch arguments.first {
case "health":
    let report = health()
    emit(report)
    exit(report.ok ? 0 : 1)
case "list-devices":
    var timeout: TimeInterval = 4
    if let flag = arguments.firstIndex(of: "--timeout") {
        guard flag + 1 < arguments.count, let seconds = TimeInterval(arguments[flag + 1]), (0.1...60).contains(seconds)
        else {
            emit(Failure(error: "--timeout expects seconds between 0.1 and 60"))
            exit(64)
        }
        timeout = seconds
    }
    let devices = CameraScanner().scan(timeout: timeout).map(describe)
    emit(DeviceList(count: devices.count, devices: devices))
default:
    emit(Failure(error: "usage: mosaic-iccore health | list-devices [--timeout seconds]"))
    exit(64)
}
