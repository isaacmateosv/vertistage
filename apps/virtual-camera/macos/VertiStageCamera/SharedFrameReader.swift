import CoreVideo
import Foundation

/// Reads the newest frame from the VertiStage shared-memory ring
/// (layout: `obs-plugin/include/vertistage_shm.h`) into a CVPixelBuffer.
final class SharedFrameReader {
    private enum Offset {
        static let magic = 0
        static let width = 16
        static let height = 20
        static let stride = 24
        static let format = 28
        static let slotSize = 32
        static let frameSeq = 40
        static let latestSlot = 48
        static let closed = 52
        static let slotSeq = 56
        static let headerSize = 128
    }

    private static let magic: UInt32 = 0x4754_5356
    private static let slotCount = 3

    private let name: String
    private var base: UnsafeRawPointer?
    private var size = 0
    private var lastSeq: UInt64 = 0

    init(name: String) {
        self.name = name
    }

    deinit {
        close()
    }

    private func open() -> Bool {
        var mappedSize = 0
        guard let pointer = name.withCString({ vs_shm_map($0, &mappedSize) }) else { return false }
        let raw = UnsafeRawPointer(pointer)
        let valid = vs_load_u32(raw + Offset.magic) == Self.magic
            && raw.load(fromByteOffset: Offset.format, as: UInt32.self) == 1
            && mappedSize >= Offset.headerSize + Self.slotCount * Int(raw.load(fromByteOffset: Offset.slotSize, as: UInt64.self))
        guard valid else {
            vs_shm_unmap(pointer, mappedSize)
            return false
        }
        base = raw
        size = mappedSize
        lastSeq = 0
        return true
    }

    private func close() {
        if let base {
            vs_shm_unmap(base, size)
        }
        base = nil
        size = 0
    }

    /// Copies the newest frame into `buffer` (scaled by row/column sampling when sizes differ).
    /// Returns false when no new frame is available.
    func copyNewFrame(into buffer: CVPixelBuffer) -> Bool {
        if base == nil && !open() { return false }
        guard let base else { return false }
        if vs_load_u32(base + Offset.closed) != 0 {
            close()
            return false
        }
        for _ in 0..<8 {
            let seq = vs_load_u64(base + Offset.frameSeq)
            if seq == 0 || seq == lastSeq { return false }
            let slot = Int(vs_load_u32(base + Offset.latestSlot)) % Self.slotCount
            let before = vs_load_u64(base + Offset.slotSeq + slot * 8)
            if before & 1 == 1 { continue }
            let width = Int(base.load(fromByteOffset: Offset.width, as: UInt32.self))
            let height = Int(base.load(fromByteOffset: Offset.height, as: UInt32.self))
            let stride = Int(base.load(fromByteOffset: Offset.stride, as: UInt32.self))
            let slotSize = Int(base.load(fromByteOffset: Offset.slotSize, as: UInt64.self))
            let source = base + Offset.headerSize + slot * slotSize
            copy(source: source, width: width, height: height, stride: stride, into: buffer)
            if vs_load_u64(base + Offset.slotSeq + slot * 8) != before { continue }
            lastSeq = before / 2
            return true
        }
        return false
    }

    private func copy(source: UnsafeRawPointer, width: Int, height: Int, stride: Int, into buffer: CVPixelBuffer) {
        CVPixelBufferLockBaseAddress(buffer, [])
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard let destination = CVPixelBufferGetBaseAddress(buffer) else { return }
        let outWidth = CVPixelBufferGetWidth(buffer)
        let outHeight = CVPixelBufferGetHeight(buffer)
        let outStride = CVPixelBufferGetBytesPerRow(buffer)
        if outWidth == width && outHeight == height {
            for row in 0..<height {
                memcpy(destination + row * outStride, source + row * stride, width * 4)
            }
            return
        }
        for row in 0..<outHeight {
            let sourceRow = source + (row * height / outHeight) * stride
            let destinationRow = (destination + row * outStride).assumingMemoryBound(to: UInt32.self)
            let pixels = sourceRow.assumingMemoryBound(to: UInt32.self)
            for column in 0..<outWidth {
                destinationRow[column] = pixels[column * width / outWidth]
            }
        }
    }
}
