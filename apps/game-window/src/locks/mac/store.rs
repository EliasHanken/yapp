//! What a game keeps, in a store of its own that macOS holds to a size.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_foundation::{NSNumber, NSURL, NSUUID};
use objc2_web_kit::WKWebsiteDataStore;
use yapp_web_game::link::StoreId;

use crate::kept;

pub struct Store {
    pub kept: Retained<WKWebsiteDataStore>,
    pub folder: kept::Folder,
}

impl Store {
    /// The store called `id`, made if there's none.
    pub fn open(id: StoreId, _stores: &Path) -> Result<Store, String> {
        let _mtm = MainThreadMarker::new().ok_or("not the main thread")?;
        let gone = || "this macOS can't hold a game to a size".to_owned();
        let class = AnyClass::get(c"_WKWebsiteDataStoreConfiguration").ok_or_else(gone)?;
        let stores = AnyClass::get(c"WKWebsiteDataStore").ok_or_else(gone)?;
        let ours = [
            sel!(initWithIdentifier:),
            sel!(setOriginQuotaRatio:),
            sel!(setTotalQuotaRatio:),
            sel!(setPerOriginStorageQuota:),
            sel!(generalStorageDirectory),
        ];
        if !ours.iter().all(|sel| class.responds_to(*sel))
            || !stores.responds_to(sel!(_initWithConfiguration:))
        {
            return Err(gone());
        }
        let id = NSUUID::from_bytes(id.0);
        // Safety: private, and checked for above; `init` methods take what `alloc` gives.
        unsafe {
            let settings: Retained<AnyObject> = {
                let new: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
                msg_send![new, initWithIdentifier: &*id]
            };
            // A share of the disk would come before the size.
            let none: Option<&NSNumber> = None;
            let _: () = msg_send![&settings, setOriginQuotaRatio: none];
            let _: () = msg_send![&settings, setTotalQuotaRatio: none];
            let _: () = msg_send![&settings, setPerOriginStorageQuota: kept::MOST as usize];
            let pages: Option<Retained<NSURL>> = msg_send![&settings, generalStorageDirectory];
            let folder = pages
                .and_then(|url| url.path())
                .and_then(|path| Some(PathBuf::from(path.to_string()).parent()?.to_owned()))
                .ok_or("this macOS doesn't say where a game's store is")?;
            let new: objc2::rc::Allocated<WKWebsiteDataStore> = msg_send![stores, alloc];
            Ok(Store {
                kept: msg_send![new, _initWithConfiguration: &*settings],
                folder: kept::Folder {
                    path: folder,
                    besides: &[],
                    remains: &[],
                },
            })
        }
    }
}
