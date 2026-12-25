//! Maps Servo's fetch destinations to the blocker and DNR request types.

use content_security_policy::Destination;
use friebrogz_blocker::RequestKind;
use friebrogz_ext::dnr::ResourceType;

pub fn request_kind(d: Destination) -> RequestKind {
    match d {
        Destination::Document => RequestKind::Document,
        Destination::IFrame | Destination::Frame => RequestKind::Subdocument,
        Destination::Style => RequestKind::Stylesheet,
        Destination::Script
        | Destination::Worker
        | Destination::SharedWorker
        | Destination::ServiceWorker
        | Destination::AudioWorklet
        | Destination::PaintWorklet => RequestKind::Script,
        Destination::Image => RequestKind::Image,
        Destination::Font => RequestKind::Font,
        Destination::Audio | Destination::Video | Destination::Track => RequestKind::Media,
        Destination::Object | Destination::Embed => RequestKind::Object,
        Destination::Report => RequestKind::Ping,
        // fetch() and XMLHttpRequest have no destination in Servo.
        Destination::None => RequestKind::Xhr,
        Destination::Json
        | Destination::Manifest
        | Destination::Text
        | Destination::WebIdentity
        | Destination::Xslt => RequestKind::Other,
    }
}

pub fn resource_type(d: Destination) -> ResourceType {
    match d {
        Destination::Document => ResourceType::MainFrame,
        Destination::IFrame | Destination::Frame => ResourceType::SubFrame,
        Destination::Style => ResourceType::Stylesheet,
        Destination::Script
        | Destination::Worker
        | Destination::SharedWorker
        | Destination::ServiceWorker
        | Destination::AudioWorklet
        | Destination::PaintWorklet => ResourceType::Script,
        Destination::Image => ResourceType::Image,
        Destination::Font => ResourceType::Font,
        Destination::Audio | Destination::Video | Destination::Track => ResourceType::Media,
        Destination::Object | Destination::Embed => ResourceType::Object,
        Destination::Report => ResourceType::Ping,
        Destination::None => ResourceType::Xmlhttprequest,
        Destination::Json
        | Destination::Manifest
        | Destination::Text
        | Destination::WebIdentity
        | Destination::Xslt => ResourceType::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        let cases = [
            (Destination::Document, RequestKind::Document, ResourceType::MainFrame),
            (Destination::IFrame, RequestKind::Subdocument, ResourceType::SubFrame),
            (Destination::Frame, RequestKind::Subdocument, ResourceType::SubFrame),
            (Destination::Style, RequestKind::Stylesheet, ResourceType::Stylesheet),
            (Destination::Script, RequestKind::Script, ResourceType::Script),
            (Destination::Worker, RequestKind::Script, ResourceType::Script),
            (Destination::SharedWorker, RequestKind::Script, ResourceType::Script),
            (Destination::ServiceWorker, RequestKind::Script, ResourceType::Script),
            (Destination::AudioWorklet, RequestKind::Script, ResourceType::Script),
            (Destination::PaintWorklet, RequestKind::Script, ResourceType::Script),
            (Destination::Image, RequestKind::Image, ResourceType::Image),
            (Destination::Font, RequestKind::Font, ResourceType::Font),
            (Destination::Audio, RequestKind::Media, ResourceType::Media),
            (Destination::Video, RequestKind::Media, ResourceType::Media),
            (Destination::Track, RequestKind::Media, ResourceType::Media),
            (Destination::Object, RequestKind::Object, ResourceType::Object),
            (Destination::Embed, RequestKind::Object, ResourceType::Object),
            (Destination::Report, RequestKind::Ping, ResourceType::Ping),
            (Destination::None, RequestKind::Xhr, ResourceType::Xmlhttprequest),
            (Destination::Manifest, RequestKind::Other, ResourceType::Other),
        ];
        for (dest, kind, res) in cases {
            assert_eq!(request_kind(dest), kind, "{dest:?}");
            assert_eq!(resource_type(dest), res, "{dest:?}");
        }
    }
}
