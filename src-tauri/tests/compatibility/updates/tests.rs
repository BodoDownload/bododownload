use super::*;
use semver::Version;

#[test]
fn optional_updates_only_belong_to_a_live_native_queue() {
    for action in [Action::Download, Action::Store, Action::Restart] {
        let mut offer = Offer {
            version: Version::new(0, 1, 1),
            required: false,
            action,
            url: String::new(),
        };
        assert!(offer.matches("0.1.1", Surface::WebView, false));
        assert!(!offer.matches("0.1.1", Surface::Native, false));
        assert!(offer.matches("0.1.1", Surface::Native, true));
        assert!(!offer.matches("0.1.1", Surface::WebView, true));
        assert!(!offer.matches("0.1.0", Surface::Native, true));
        // An old badge cannot accept a new mandatory policy for the same version.
        offer.required = true;
        assert!(!offer.matches("0.1.1", Surface::Native, true));
        assert!(offer.matches("0.1.1", Surface::WebView, true));
        assert!(offer.matches("0.1.1", Surface::WebView, false));
    }
}
