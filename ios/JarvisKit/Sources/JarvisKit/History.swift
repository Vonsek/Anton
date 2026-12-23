/// Each host page ends at the exact message that was on screen. The host
/// filters internal traffic before applying the page limit.
public struct HistoryPage: Decodable, Sendable {
    private let team: String
    private let messages: [ChatLine]

    public func rows(for chat: ChatID, hostTeam: String, until boundary: String, lead: String, direct: Bool = false) throws -> [ThreadLine] {
        guard team == hostTeam, !boundary.isEmpty, messages.last?.id == boundary,
              messages.count <= 60 else { throw JarvisError.decoding }
        var seen = Set<String>()
        return try messages.map { message in
            let addressedToOwner = message.to == ownerName
            let withAnton = direct || chat == .jarvis
            let fromOwner = message.isFromOwner &&
                (withAnton || message.to == "lead" || message.to == lead)
            let incoming = withAnton && ["discord", briefSender].contains(message.from)
            guard addressedToOwner || fromOwner || incoming,
                  let id = message.id, !id.isEmpty, seen.insert(id).inserted else {
                throw JarvisError.decoding
            }
            return ThreadLine(id: id, sender: Present.senderName(message.from, chat: chat),
                              text: message.text, at: message.at, isMine: message.isFromOwner,
                              isPending: false, messageID: id, linked: message.isFromOwner ? nil : message.linked)
        }
    }
}
