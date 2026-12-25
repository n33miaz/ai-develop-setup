// Prints the first picture that shows the text. usage: find-text <text> <picture>...
import Foundation
import Vision

let wanted = CommandLine.arguments[1].lowercased()
for path in CommandLine.arguments.dropFirst(2) {
    let request = VNRecognizeTextRequest()
    request.recognitionLanguages = ["en-US"]
    try? VNImageRequestHandler(url: URL(fileURLWithPath: path)).perform([request])
    let lines = (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }
    if lines.joined(separator: " ").lowercased().contains(wanted) {
        print(path)
        exit(0)
    }
}
exit(1)
