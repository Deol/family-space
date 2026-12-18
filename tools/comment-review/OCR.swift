import Foundation
import Vision
import ImageIO
import CoreGraphics
import CryptoKit

private let reviewFormat = "family-space.comment-review"
private let schemaVersion = 1
private let maxImageBytes = 100 * 1024 * 1024

private struct Options {
    var image = ""
    var output = ""
    var languages = ["zh-Hans", "en-US"]
    var languagesWereSet = false
}

private struct Observation {
    let visionIndex: Int
    let text: String
    let textData: Data
    let confidence: Double
    let x: Double
    let y: Double
    let width: Double
    let height: Double
}

private func stderr(_ message: String) {
    FileHandle.standardError.write(Data(message.utf8))
}

private func fail(_ message: String) -> Never {
    stderr("错误：\(message)\n")
    exit(1)
}

private func usage() {
    let text = """
    用法：comment-review-ocr --image 已授权截图.png --output 待核对稿.json [--language zh-Hans --language en-US]

    使用 macOS 自带 Vision；只读取 --image 明确指定的本机 PNG/JPG/JPEG。
    输出必须是尚不存在的文件；识别文字只写入审核稿，不在终端展示。
    """
    FileHandle.standardOutput.write(Data((text + "\n").utf8))
}

private func parseOptions() -> Options {
    var options = Options()
    var args = Array(CommandLine.arguments.dropFirst())
    while !args.isEmpty {
        let argument = args.removeFirst()
        switch argument {
        case "--image":
            guard !args.isEmpty else { fail("--image 缺少路径") }
            options.image = args.removeFirst()
        case "--output":
            guard !args.isEmpty else { fail("--output 缺少路径") }
            options.output = args.removeFirst()
        case "--language":
            guard !args.isEmpty else { fail("--language 缺少语言代码") }
            if !options.languagesWereSet {
                options.languages = []
                options.languagesWereSet = true
            }
            options.languages.append(args.removeFirst())
        case "-h", "--help":
            usage()
            exit(0)
        default:
            fail("未知参数；使用 --help 查看用法")
        }
    }
    guard !options.image.isEmpty, !options.output.isEmpty else {
        fail("必须明确指定 --image 和 --output")
    }
    guard !options.languages.isEmpty,
          options.languages.allSatisfy({ !$0.isEmpty && $0.utf8.count <= 32 && !$0.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains) }) else {
        fail("识别语言无效")
    }
    for path in [options.image, options.output] {
        guard !path.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains) else {
            fail("路径不能包含控制字符")
        }
    }
    return options
}

private func absolutePath(_ path: String) -> String {
    URL(fileURLWithPath: path,
        relativeTo: URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true))
        .standardizedFileURL.path
}

private func readExplicitRegularFile(_ path: String) -> Data {
    let fd = path.withCString { open($0, O_RDONLY | O_NOFOLLOW) }
    guard fd >= 0 else { fail("无法打开明确指定的图片，或该路径是符号链接") }
    defer { close(fd) }

    var info = stat()
    guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG else {
        fail("图片必须是普通文件，不能是目录、设备或符号链接")
    }
    guard info.st_size > 0, info.st_size <= maxImageBytes else {
        fail("图片为空或超过 100 MiB")
    }

    var data = Data()
    data.reserveCapacity(Int(info.st_size))
    var buffer = [UInt8](repeating: 0, count: 1024 * 1024)
    while true {
        let count = read(fd, &buffer, buffer.count)
        if count > 0 {
            data.append(buffer, count: count)
            guard data.count <= maxImageBytes else { fail("图片超过 100 MiB") }
        } else if count == 0 {
            break
        } else if errno != EINTR {
            fail("读取图片失败")
        }
    }
    guard !data.isEmpty else { fail("图片为空") }
    return data
}

private func writeNewFile(_ data: Data, path: String) {
    let url = URL(fileURLWithPath: path)
    let parent = url.deletingLastPathComponent().path
    var parentInfo = stat()
    guard parent.withCString({ lstat($0, &parentInfo) }) == 0,
          (parentInfo.st_mode & S_IFMT) == S_IFDIR else {
        fail("输出目录不存在或是符号链接")
    }

    let fd = path.withCString { open($0, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o600) }
    guard fd >= 0 else {
        if errno == EEXIST {
            fail("输出文件已存在，拒绝覆盖")
        }
        fail("无法创建输出文件")
    }
    defer { close(fd) }
    _ = fchmod(fd, 0o600)

    var failed = false
    data.withUnsafeBytes { rawBuffer in
        guard let base = rawBuffer.baseAddress else { return }
        var offset = 0
        while offset < rawBuffer.count {
            let written = write(fd, base.advanced(by: offset), rawBuffer.count - offset)
            if written > 0 {
                offset += written
            } else if written < 0 && errno == EINTR {
                continue
            } else {
                failed = true
                break
            }
        }
    }
    guard !failed else { fail("写入输出文件失败") }
    guard fsync(fd) == 0 else { fail("同步输出文件失败") }
}

private func imageOrientation(_ raw: UInt32) -> CGImagePropertyOrientation {
    CGImagePropertyOrientation(rawValue: raw) ?? .up
}

private func makeReview(options: Options, imagePath: String, data: Data) -> (json: Data, count: Int) {
    let ext = URL(fileURLWithPath: imagePath).pathExtension.lowercased()
    guard ["png", "jpg", "jpeg"].contains(ext) else {
        fail("只接受扩展名为 .png、.jpg 或 .jpeg 的明确授权离线截图")
    }

    let sourceOptions = [kCGImageSourceShouldCache: false] as CFDictionary
    guard let source = CGImageSourceCreateWithData(data as CFData, sourceOptions),
          CGImageSourceGetCount(source) > 0,
          let sourceType = CGImageSourceGetType(source) as String? else {
        fail("无法解码 PNG/JPG 图片")
    }
    if ext == "png" {
        guard sourceType == "public.png" else { fail("扩展名与实际图片格式不一致") }
    } else {
        guard sourceType == "public.jpeg" else { fail("扩展名与实际图片格式不一致") }
    }

    guard let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          let width = properties[kCGImagePropertyPixelWidth] as? Int,
          let height = properties[kCGImagePropertyPixelHeight] as? Int,
          width > 0, height > 0 else {
        fail("无法读取图片尺寸")
    }
    let orientationRaw = properties[kCGImagePropertyOrientation] as? UInt32 ?? 1
    let orientation = imageOrientation(orientationRaw)
    guard let image = CGImageSourceCreateImageAtIndex(source, 0, sourceOptions) else {
        fail("无法解码图片像素")
    }

    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    request.recognitionLanguages = options.languages
    request.revision = VNRecognizeTextRequest.currentRevision
    request.minimumTextHeight = 0

    do {
        let supported = try request.supportedRecognitionLanguages()
        guard options.languages.allSatisfy({ supported.contains($0) }) else {
            fail("当前 macOS Vision 不支持所选识别语言")
        }
    } catch {
        fail("无法确认 Vision 识别语言")
    }

    do {
        let handler = VNImageRequestHandler(cgImage: image, orientation: orientation, options: [:])
        try handler.perform([request])
    } catch {
        fail("Vision OCR 执行失败")
    }

    var observations: [Observation] = []
    for (index, item) in (request.results ?? []).enumerated() {
        guard let candidate = item.topCandidates(1).first else { continue }
        let box = item.boundingBox
        let values = [box.origin.x, box.origin.y, box.size.width, box.size.height, Double(candidate.confidence)]
        guard values.allSatisfy({ $0.isFinite }) else { continue }
        observations.append(Observation(
            visionIndex: index,
            text: candidate.string,
            textData: Data(candidate.string.utf8),
            confidence: Double(candidate.confidence),
            x: box.origin.x,
            y: box.origin.y,
            width: box.size.width,
            height: box.size.height
        ))
    }

    // Vision 不保证返回顺序。按归一化上边缘从上到下、再按 x 从左到右排列。
    observations.sort { left, right in
        let leftTop = left.y + left.height
        let rightTop = right.y + right.height
        if leftTop != rightTop { return leftTop > rightTop }
        if left.x != right.x { return left.x < right.x }
        return left.visionIndex < right.visionIndex
    }

    let digest = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    let mediaType = ext == "png" ? "image/png" : "image/jpeg"
    let evidence: [String: Any] = [
        "file_name": URL(fileURLWithPath: imagePath).lastPathComponent,
        "source_path": imagePath,
        "bytes": data.count,
        "sha256": digest,
        "pixel_width": width,
        "pixel_height": height,
        "image_orientation": Int(orientation.rawValue),
        "media_type": mediaType,
        "ocr": [
            "engine": "Apple Vision VNRecognizeTextRequest",
            "revision": request.revision,
            "recognition_level": "accurate",
            "languages": options.languages,
            "language_correction": true,
            "reading_order": "top-to-bottom,left-to-right",
            "bounding_box": [
                "unit": "normalized",
                "origin": "bottom-left"
            ]
        ]
    ]

    let mayMiss = [
        "截图边界外、折叠、未加载或未显示的评论与回复",
        "OCR 漏识或误识的文字、emoji、贴图、图片附件及非文字内容",
        "目标、作者、父评论、时间精度和回复关系均须人工确认"
    ]
    var entries: [[String: Any]] = []
    for (order, observation) in observations.enumerated() {
        let entry: [String: Any] = [
            "review_id": String(format: "ocr-%06d", order + 1),
            "status": "pending",
            "origin": "ocr",
            "evidence_applies": true,
            "ocr": [
                "order": order,
                "vision_index": observation.visionIndex,
                "confidence": observation.confidence,
                "box": [
                    "x": observation.x,
                    "y": observation.y,
                    "width": observation.width,
                    "height": observation.height,
                    "unit": "normalized",
                    "origin": "bottom-left"
                ],
                "text": observation.text,
                "text_utf8_base64": observation.textData.base64EncodedString()
            ],
            "comment": [
                "id": "",
                "target_kind": "",
                "target_id": "",
                "author_id": "",
                "author_name": NSNull(),
                "parent_id": NSNull(),
                "body": observation.text,
                "time_raw": NSNull(),
                "updated_at": NSNull(),
                "at_ms": NSNull(),
                "attachment_id": NSNull(),
                "metadata": [String: Any]()
            ],
            "confirmation": [
                "target": false,
                "author": false,
                "parent": false,
                "time": false,
                "emoji": false,
                "replies": false
            ],
            "time_precision": NSNull(),
            "note": ""
        ]
        entries.append(entry)
    }

    let review: [String: Any] = [
        "format": reviewFormat,
        "schema_version": schemaVersion,
        "generator": [
            "name": "comment-review-ocr",
            "version": "1.0"
        ],
        "evidence": evidence,
        "review": [
            "status": "pending",
            "coverage_confirmed": false,
            "may_miss": mayMiss,
            "note": "待人工对照原截图核对；未核准条目不会进入清单"
        ],
        "entries": entries
    ]

    guard JSONSerialization.isValidJSONObject(review) else {
        fail("内部错误：审核稿不是合法 JSON 对象")
    }
    do {
        var output = try JSONSerialization.data(
            withJSONObject: review,
            options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        )
        output.append(0x0A)
        return (output, entries.count)
    } catch {
        fail("序列化审核稿失败")
    }
}

private func main() {
    let options = parseOptions()
    let imagePath = absolutePath(options.image)
    let outputPath = absolutePath(options.output)
    let data = readExplicitRegularFile(imagePath)
    let result = makeReview(options: options, imagePath: imagePath, data: data)
    writeNewFile(result.json, path: outputPath)
    let message = "已生成待核对稿：\(result.count) 个文本框；未在终端展示识别内容。输出：\t\(outputPath)\n"
    FileHandle.standardOutput.write(Data(message.utf8))
}

main()