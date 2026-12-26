// Reads the text of pictures of the screen.
// find-text <text> <shape> <picture>...   prints the first picture that shows the text with that shape,
//                                         portrait or landscape, and the clockwise turn that makes it upright
// find-text --layout <picture>            prints each line of text with its box, in pixels; fails when it cannot
//                                         read the picture
// Ends with 1 when no picture has the text and with 2 when the reading itself fails.
import Foundation
import ImageIO
import Vision

func size(_ path: String) -> (width: Int, height: Int)? {
    let url = URL(fileURLWithPath: path) as CFURL
    guard let source = CGImageSourceCreateWithURL(url, nil),
        let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else { return nil }
    return (image.width, image.height)
}

func read(_ path: String, _ turn: CGImagePropertyOrientation = .up) -> [VNRecognizedTextObservation] {
    let request = VNRecognizeTextRequest()
    request.recognitionLanguages = ["en-US"]
    do {
        try VNImageRequestHandler(url: URL(fileURLWithPath: path), orientation: turn).perform([request])
    } catch {
        FileHandle.standardError.write(Data("cannot read the text of \(path): \(error)\n".utf8))
        exit(2)
    }
    return request.results ?? []
}

func text(_ observation: VNRecognizedTextObservation) -> String {
    observation.topCandidates(1).first?.string ?? ""
}

let arguments = CommandLine.arguments
if arguments[1] == "--layout" {
    guard let image = size(arguments[2]) else {
        FileHandle.standardError.write(Data("cannot read \(arguments[2])\n".utf8))
        exit(1)
    }
    print("  picture \(image.width)x\(image.height)")
    for observation in read(arguments[2]) {
        // Vision counts from the bottom left corner.
        let box = VNImageRectForNormalizedRect(observation.boundingBox, image.width, image.height)
        let top = image.height - Int(box.maxY)
        let bottom = image.height - Int(box.minY)
        print("  [\(Int(box.minX)),\(top)][\(Int(box.maxX)),\(bottom)] \(text(observation))")
    }
    exit(0)
}
let wanted = arguments[1].lowercased()
let landscape = arguments[2] == "landscape"
for path in arguments.dropFirst(3) {
    guard let (width, height) = size(path) else { continue }
    var turns: [(CGImagePropertyOrientation, Int)] = [(.up, 0)]
    // Vision also reads upside down text: the turn that fits "Rotate Left" goes first.
    if landscape && height > width { turns = [(.left, 270), (.right, 90)] }
    if !landscape && width > height { turns = [] }
    for (orientation, degrees) in turns {
        let (across, down) = degrees == 0 ? (width, height) : (height, width)
        // Vision also reads sideways text: a line of upright text is wider than tall.
        let lines = read(path, orientation).filter {
            $0.boundingBox.width * CGFloat(across) > $0.boundingBox.height * CGFloat(down)
        }
        if lines.map(text).joined(separator: " ").lowercased().contains(wanted) {
            print(path, degrees)
            exit(0)
        }
    }
}
exit(1)
