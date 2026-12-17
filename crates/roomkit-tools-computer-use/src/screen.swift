// Keep the main display open for the session. stdout carries frames to the local demo only.
import CoreImage
import ImageIO
import ScreenCaptureKit

final class Display: NSObject, SCStreamOutput, SCStreamDelegate {
    private let context = CIContext(options: [.cacheIntermediates: false])
    private let quality = CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String)
    private let color = CGColorSpace(name: CGColorSpace.sRGB)!

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        exit(1)
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer,
                of type: SCStreamOutputType) {
        guard type == .screen, sample.isValid,
              let metadata = CMSampleBufferGetSampleAttachmentsArray(
                sample, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              metadata.first?[.status] as? Int == SCFrameStatus.complete.rawValue,
              let buffer = sample.imageBuffer,
              let jpeg = context.jpegRepresentation(of: CIImage(cvPixelBuffer: buffer),
                  colorSpace: color, options: [quality: 0.86])
        else { return }
        let header = "\(CVPixelBufferGetWidth(buffer)) \(CVPixelBufferGetHeight(buffer)) \(jpeg.count)\n"
        FileHandle.standardOutput.write(Data(header.utf8))
        FileHandle.standardOutput.write(jpeg)
    }
}

func capture() async throws {
    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
    guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() })
    else { exit(1) }
    let config = SCStreamConfiguration()
    let scale = min(1, 1568.0 / Double(max(display.width, display.height)))
    config.width = Int((Double(display.width) * scale).rounded())
    config.height = Int((Double(display.height) * scale).rounded())
    config.minimumFrameInterval = CMTime(value: 1, timescale: 6)
    config.showsCursor = true
    let output = Display()
    let stream = SCStream(filter: SCContentFilter(display: display, excludingWindows: []),
                          configuration: config, delegate: output)
    try stream.addStreamOutput(output, type: .screen, sampleHandlerQueue: DispatchQueue(label: "display"))
    try await stream.startCapture()
    // EOF closes the session even if the parent exits unexpectedly.
    for try await _ in FileHandle.standardInput.bytes {}
    try await stream.stopCapture()
}

do {
    try await capture()
} catch {
    exit(1)
}
