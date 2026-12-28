//! Extension unit (XU) access policy.
//!
//! Every XU query goes through [`XuPolicy::check`], which returns a [`CheckedXuRequest`].
//! Backends accept nothing else, and that type has no other constructor. Only a read
//! tier exists: there is no way to obtain a checked `SET_CUR`.
//!
//! Unit names come from static analysis of the vendor application; what the selectors
//! mean is a hypothesis.

use serde::Serialize;

use crate::descriptor::{Descriptors, ExtensionUnit};

/// Extension units this crate knows by GUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum XuUnit {
    DeviceInformation,
    VideopipeControl,
    PeripheralControl,
    VideoStatistics,
    /// Vendor command channel: every query is denied.
    Realtek,
}

impl XuUnit {
    const ALL: [Self; 5] = [
        Self::DeviceInformation,
        Self::VideopipeControl,
        Self::PeripheralControl,
        Self::VideoStatistics,
        Self::Realtek,
    ];

    /// Canonical upper case text form.
    pub fn guid(self) -> &'static str {
        match self {
            Self::DeviceInformation => "69678EE4-410F-40DB-A850-7420D7D8240E",
            Self::VideopipeControl => "49E40215-F434-47FE-B158-0E885023E51B",
            Self::PeripheralControl => "FFE52D21-8030-4E2C-82D9-F587D00540BD",
            Self::VideoStatistics => "5A6D654C-7E35-4D4E-810D-069D15E0F79B",
            Self::Realtek => "1229A78C-47B4-4094-B0CE-DB07386FB938",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::DeviceInformation => "Device Information",
            Self::VideopipeControl => "Videopipe Control",
            Self::PeripheralControl => "Peripheral Control",
            Self::VideoStatistics => "Video Statistics",
            Self::Realtek => "Realtek",
        }
    }

    pub fn from_guid(guid: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|unit| unit.guid().eq_ignore_ascii_case(guid))
    }
}

/// UVC class-specific request codes that concern a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum XuQuery {
    GetInfo,
    GetLen,
    GetCur,
    GetMin,
    GetMax,
    GetDef,
    GetRes,
    SetCur,
}

/// `(unit, selector)` pairs whose value may be read.
const GET_CUR_ALLOWED: [(XuUnit, u8); 2] = [
    (XuUnit::DeviceInformation, 1),
    (XuUnit::PeripheralControl, 16),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum XuDenied {
    #[error("writing to extension units is not allowed")]
    Write,
    #[error("the Realtek vendor command unit is never accessed")]
    Realtek,
    #[error("unknown extension unit GUID")]
    UnknownUnit,
    #[error("more than one unit of the camera has this GUID")]
    AmbiguousUnit,
    #[error("the camera's descriptor does not declare this unit and selector")]
    NotDeclared,
    #[error("this query is not on the read allowlist")]
    NotAllowed,
    #[error("the discovery selector is one the Realtek unit declares")]
    DiscoveryRefused,
}

/// A query that passed the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedXuRequest {
    unit: XuUnit,
    unit_id: u8,
    selector: u8,
    query: XuQuery,
}

impl CheckedXuRequest {
    pub fn unit(&self) -> XuUnit {
        self.unit
    }

    /// Unit id as the camera's descriptor declares it.
    pub fn unit_id(&self) -> u8 {
        self.unit_id
    }

    pub fn selector(&self) -> u8 {
        self.selector
    }

    pub fn query(&self) -> XuQuery {
        self.query
    }
}

pub struct XuPolicy;

fn extension_units(descriptors: &Descriptors) -> impl Iterator<Item = &ExtensionUnit> {
    descriptors
        .video_control
        .iter()
        .flat_map(|vc| &vc.extension_units)
}

impl XuPolicy {
    pub fn check(
        descriptors: &Descriptors,
        guid: &str,
        selector: u8,
        query: XuQuery,
    ) -> Result<CheckedXuRequest, XuDenied> {
        if query == XuQuery::SetCur {
            return Err(XuDenied::Write);
        }
        let unit = XuUnit::from_guid(guid).ok_or(XuDenied::UnknownUnit)?;
        if unit == XuUnit::Realtek {
            return Err(XuDenied::Realtek);
        }
        match query {
            XuQuery::GetInfo | XuQuery::GetLen => {}
            XuQuery::GetCur if GET_CUR_ALLOWED.contains(&(unit, selector)) => {}
            _ => return Err(XuDenied::NotAllowed),
        }
        let mut matching =
            extension_units(descriptors).filter(|x| x.guid.eq_ignore_ascii_case(unit.guid()));
        let found = matching.next().ok_or(XuDenied::NotDeclared)?;
        if matching.next().is_some() {
            return Err(XuDenied::AmbiguousUnit);
        }
        if !found.selectors.contains(&selector) {
            return Err(XuDenied::NotDeclared);
        }
        Ok(CheckedXuRequest {
            unit,
            unit_id: found.id,
            selector,
            query,
        })
    }

    /// The units with an allowed request, in descriptor order.
    pub fn units(descriptors: &Descriptors) -> Vec<XuUnit> {
        let mut units: Vec<XuUnit> = Self::allowed_requests(descriptors)
            .iter()
            .map(CheckedXuRequest::unit)
            .collect();
        units.dedup();
        units
    }

    /// The one request used to find a unit's node where nodes cannot be addressed by
    /// unit id: a length read of its lowest allowed selector other than 10 and 11. It is
    /// sent to nodes not yet known to be this unit, so a selector that the Realtek unit
    /// declares is refused.
    pub fn discovery_request(
        descriptors: &Descriptors,
        unit: XuUnit,
    ) -> Result<CheckedXuRequest, XuDenied> {
        let lowest = Self::allowed_requests(descriptors)
            .into_iter()
            .filter(|r| r.unit == unit && r.query == XuQuery::GetLen)
            .filter(|r| !matches!(r.selector, 10 | 11))
            .min_by_key(|r| r.selector)
            .ok_or(XuDenied::NotDeclared)?;
        let realtek = XuUnit::Realtek.guid();
        if extension_units(descriptors)
            .filter(|x| x.guid.eq_ignore_ascii_case(realtek))
            .any(|x| x.selectors.contains(&lowest.selector))
        {
            return Err(XuDenied::DiscoveryRefused);
        }
        Ok(lowest)
    }

    /// Every allowed request for this camera, in descriptor and selector order.
    pub fn allowed_requests(descriptors: &Descriptors) -> Vec<CheckedXuRequest> {
        let mut requests = Vec::new();
        for unit in extension_units(descriptors) {
            for &selector in &unit.selectors {
                for query in [XuQuery::GetLen, XuQuery::GetInfo, XuQuery::GetCur] {
                    requests.extend(Self::check(descriptors, &unit.guid, selector, query));
                }
            }
        }
        requests
    }
}
