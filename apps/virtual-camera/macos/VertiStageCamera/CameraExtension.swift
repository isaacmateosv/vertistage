import CoreMediaIO
import CoreVideo
import Foundation
import IOKit.audio
import os.log

/// "VertiStage Camera": a CoreMediaIO camera extension that presents the VertiStage 9:16 output
/// to Zoom, TikTok Live Studio, Instagram, OBS and any other camera app.
let cameraWidth: Int32 = 1080
let cameraHeight: Int32 = 1920
let cameraFrameRate = 30
/// Must match the shared-memory name VertiStage publishes for the virtual camera. Sandboxed
/// extensions may only open names prefixed with their app group: "<TeamID>.com.vertistage/vcam".
let sharedMemoryName = (Bundle.main.object(forInfoDictionaryKey: "VertiStageSharedMemoryName") as? String) ?? "vertistage-live"

private let log = Logger(subsystem: "com.vertistage.studio.camera", category: "extension")

final class CameraDeviceSource: NSObject, CMIOExtensionDeviceSource {
    private(set) var device: CMIOExtensionDevice!
    private var streamSource: CameraStreamSource!
    private var streamingCount = 0
    private var timer: DispatchSourceTimer?
    private let timerQueue = DispatchQueue(label: "com.vertistage.camera.timer", qos: .userInteractive)
    private var formatDescription: CMFormatDescription?
    private var bufferPool: CVPixelBufferPool?
    private let reader = SharedFrameReader(name: sharedMemoryName)
    private var lastBuffer: CVPixelBuffer?

    init(localizedName: String) {
        super.init()
        device = CMIOExtensionDevice(localizedName: localizedName, deviceID: UUID(), legacyDeviceID: nil, source: self)
        CMVideoFormatDescriptionCreate(allocator: kCFAllocatorDefault, codecType: kCVPixelFormatType_32BGRA, width: cameraWidth, height: cameraHeight, extensions: nil, formatDescriptionOut: &formatDescription)
        let attributes: NSDictionary = [
            kCVPixelBufferWidthKey: cameraWidth,
            kCVPixelBufferHeightKey: cameraHeight,
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
            kCVPixelBufferIOSurfacePropertiesKey: [:] as NSDictionary,
        ]
        CVPixelBufferPoolCreate(kCFAllocatorDefault, nil, attributes, &bufferPool)
        guard let formatDescription else {
            log.error("could not create the video format description")
            return
        }
        let frameDuration = CMTime(value: 1, timescale: CMTimeScale(cameraFrameRate))
        let format = CMIOExtensionStreamFormat(formatDescription: formatDescription, maxFrameDuration: frameDuration, minFrameDuration: frameDuration, validFrameDurations: nil)
        streamSource = CameraStreamSource(localizedName: "VertiStage Camera Video", streamID: UUID(), streamFormat: format, device: device)
        do {
            try device.addStream(streamSource.stream)
        } catch {
            log.error("could not add the stream: \(error.localizedDescription, privacy: .public)")
        }
    }

    var availableProperties: Set<CMIOExtensionProperty> { [.deviceTransportType, .deviceModel] }

    func deviceProperties(forProperties properties: Set<CMIOExtensionProperty>) throws -> CMIOExtensionDeviceProperties {
        let deviceProperties = CMIOExtensionDeviceProperties(dictionary: [:])
        if properties.contains(.deviceTransportType) {
            deviceProperties.transportType = kIOAudioDeviceTransportTypeVirtual
        }
        if properties.contains(.deviceModel) {
            deviceProperties.model = "VertiStage Camera"
        }
        return deviceProperties
    }

    func setDeviceProperties(_ deviceProperties: CMIOExtensionDeviceProperties) throws {}

    func startStreaming() {
        streamingCount += 1
        guard timer == nil else { return }
        let timer = DispatchSource.makeTimerSource(flags: .strict, queue: timerQueue)
        timer.schedule(deadline: .now(), repeating: 1.0 / Double(cameraFrameRate), leeway: .milliseconds(1))
        timer.setEventHandler { [weak self] in self?.emitFrame() }
        timer.resume()
        self.timer = timer
    }

    func stopStreaming() {
        streamingCount = max(0, streamingCount - 1)
        if streamingCount == 0 {
            timer?.cancel()
            timer = nil
        }
    }

    /// Sends the newest VertiStage frame, repeating the previous one (or black) when VertiStage
    /// has not produced a new frame, so client apps never stall.
    private func emitFrame() {
        guard let bufferPool, let formatDescription else { return }
        var buffer: CVPixelBuffer?
        if CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, bufferPool, &buffer) != kCVReturnSuccess { return }
        guard let buffer else { return }
        if reader.copyNewFrame(into: buffer) {
            lastBuffer = buffer
        } else if let previous = lastBuffer {
            send(previous, format: formatDescription)
            return
        } else {
            fillBlack(buffer)
        }
        send(buffer, format: formatDescription)
    }

    private func send(_ buffer: CVPixelBuffer, format: CMFormatDescription) {
        let now = CMClockGetTime(CMClockGetHostTimeClock())
        var timing = CMSampleTimingInfo(duration: CMTime(value: 1, timescale: CMTimeScale(cameraFrameRate)), presentationTimeStamp: now, decodeTimeStamp: .invalid)
        var sample: CMSampleBuffer?
        let status = CMSampleBufferCreateForImageBuffer(allocator: kCFAllocatorDefault, imageBuffer: buffer, dataReady: true, makeDataReadyCallback: nil, refcon: nil, formatDescription: format, sampleTiming: &timing, sampleBufferOut: &sample)
        guard status == noErr, let sample else { return }
        streamSource.stream.send(sample, discontinuity: [], hostTimeInNanoseconds: UInt64(now.seconds * Double(NSEC_PER_SEC)))
    }

    private func fillBlack(_ buffer: CVPixelBuffer) {
        CVPixelBufferLockBaseAddress(buffer, [])
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        if let base = CVPixelBufferGetBaseAddress(buffer) {
            memset(base, 0, CVPixelBufferGetBytesPerRow(buffer) * CVPixelBufferGetHeight(buffer))
        }
    }
}

final class CameraStreamSource: NSObject, CMIOExtensionStreamSource {
    private(set) var stream: CMIOExtensionStream!
    let device: CMIOExtensionDevice
    private let streamFormat: CMIOExtensionStreamFormat

    init(localizedName: String, streamID: UUID, streamFormat: CMIOExtensionStreamFormat, device: CMIOExtensionDevice) {
        self.device = device
        self.streamFormat = streamFormat
        super.init()
        stream = CMIOExtensionStream(localizedName: localizedName, streamID: streamID, direction: .source, clockType: .hostTime, source: self)
    }

    var formats: [CMIOExtensionStreamFormat] { [streamFormat] }

    var availableProperties: Set<CMIOExtensionProperty> { [.streamActiveFormatIndex, .streamFrameDuration] }

    func streamProperties(forProperties properties: Set<CMIOExtensionProperty>) throws -> CMIOExtensionStreamProperties {
        let streamProperties = CMIOExtensionStreamProperties(dictionary: [:])
        if properties.contains(.streamActiveFormatIndex) {
            streamProperties.activeFormatIndex = 0
        }
        if properties.contains(.streamFrameDuration) {
            streamProperties.frameDuration = CMTime(value: 1, timescale: CMTimeScale(cameraFrameRate))
        }
        return streamProperties
    }

    func setStreamProperties(_ streamProperties: CMIOExtensionStreamProperties) throws {}

    func authorizedToStartStream(for client: CMIOExtensionClient) -> Bool { true }

    func startStream() throws {
        (device.source as? CameraDeviceSource)?.startStreaming()
    }

    func stopStream() throws {
        (device.source as? CameraDeviceSource)?.stopStreaming()
    }
}

final class CameraProviderSource: NSObject, CMIOExtensionProviderSource {
    private(set) var provider: CMIOExtensionProvider!
    private var deviceSource: CameraDeviceSource!

    init(clientQueue: DispatchQueue?) {
        super.init()
        provider = CMIOExtensionProvider(source: self, clientQueue: clientQueue)
        deviceSource = CameraDeviceSource(localizedName: "VertiStage Camera")
        do {
            try provider.addDevice(deviceSource.device)
        } catch {
            log.error("could not add the device: \(error.localizedDescription, privacy: .public)")
        }
    }

    func connect(to client: CMIOExtensionClient) throws {}

    func disconnect(from client: CMIOExtensionClient) {}

    var availableProperties: Set<CMIOExtensionProperty> { [.providerManufacturer] }

    func providerProperties(forProperties properties: Set<CMIOExtensionProperty>) throws -> CMIOExtensionProviderProperties {
        let providerProperties = CMIOExtensionProviderProperties(dictionary: [:])
        if properties.contains(.providerManufacturer) {
            providerProperties.manufacturer = "VertiStage"
        }
        return providerProperties
    }

    func setProviderProperties(_ providerProperties: CMIOExtensionProviderProperties) throws {}
}
