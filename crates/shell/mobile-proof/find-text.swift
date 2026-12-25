// Reads the text of pictures of the screen.
// find-text <text> <turns> <picture>...   prints the first picture that shows the text and the clockwise
//                                         turn, one of the comma separated `turns`, that makes it upright
// find-text --layout <picture>            prints each line of text with its box, in pixels
import Foundation
import ImageIO
import Vision

func read(_ path: String, _ turn: CGImagePropertyOrientation = .up) -> [VNRecognizedTextObservation] {
    let request = VNRecognizeTextRequest()
    request.recognitionLanguages = ["en-US"]
    try? VNImageRequestHandler(url: URL(fileURLWithPath: path), orientation: turn).perform([request])
    return request.results ?? []
}

func text(_ observation: VNRecognizedTextObservation) -> String {
    observation.topCandidates(1).first?.string ?? ""
}

let arguments = CommandLine.arguments
if arguments[1] == "--layout" {
    let url = URL(fileURLWithPath: arguments[2]) as CFURL
    guard let source = CGImageSourceCreateWithURL(url, nil),
        let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else { exit(1) }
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
let orientations: [String: CGImagePropertyOrientation] = ["0": .up, "90": .right, "270": .left]
let wanted = arguments[1].lowercased()
for path in arguments.dropFirst(3) {
    for turn in arguments[2].split(separator: ",").map(String.init) {
        let lines = read(path, orientations[turn]!).map(text).joined(separator: " ")
        if lines.lowercased().contains(wanted) {
            print(path, turn)
            exit(0)
        }
    }
}
exit(1)
