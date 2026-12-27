import Foundation

// Keep the full precision of saved and fetched values when opening an editor.
public func financeNumberText(_ value: Double, locale: Locale = .current) -> String {
    String(value).replacingOccurrences(of: ".", with: locale.decimalSeparator ?? ".")
}

public func financeNumber(_ text: String, locale: Locale = .current) -> Double? {
    let decimal = locale.decimalSeparator ?? "."
    let input = text.trimmingCharacters(in: .whitespacesAndNewlines)
    // Double accepts a dot even where it is a grouping separator.
    guard decimal == "." || !input.contains("."),
          let value = Double(input.replacingOccurrences(of: decimal, with: ".")),
          value.isFinite else { return nil }
    return value
}
