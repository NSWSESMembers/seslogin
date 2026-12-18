//! Activity categories: the `category` table. The row type and [`CategoryStore`], the
//! slice of the database that stores them.

use super::{HasID, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub is_virtual: bool,
    pub nitc_participant_type: Option<String>,
    pub nitc_group_id: Option<String>,
    /// The kiosk group the category sits under ("Training"). Display metadata
    /// duplicated from the kiosk's hard-coded tree for the mobile app.
    pub group_name: Option<String>,
    /// The short name the kiosk shows ("AIIMS").
    pub short_name: Option<String>,
    /// The kiosk icon's file stem ("aiims").
    pub icon: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

impl Category {
    pub fn display(&self) -> CategoryDisplay {
        CategoryDisplay {
            group_name: self.group_name.clone(),
            short_name: self.short_name.clone(),
            icon: self.icon.clone(),
        }
    }
}

/// A category's optional display metadata. Writes replace all three: `None` removes
/// the attribute.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CategoryDisplay {
    pub group_name: Option<String>,
    pub short_name: Option<String>,
    pub icon: Option<String>,
}

impl HasID for Category {
    fn id(&self) -> &str {
        &self.id
    }
}

/// The `category` table: the activity types a period is filed under. One of the domain traits
/// [`super::Handler`] is made of.
pub trait CategoryStore: Sync {
    fn list_categories(&self) -> impl Future<Output = Result<Vec<Category>>> + Send;
    fn get_categories<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> impl Future<Output = Result<Vec<Option<Category>>>> + Send;
    fn create_category(
        &self,
        id: Option<&str>,
        name: &str,
        is_virtual: bool,
        nitc_group_id: Option<&str>,
        nitc_participant_type: Option<&str>,
        display: &CategoryDisplay,
    ) -> impl Future<Output = Result<Category>> + Send;
    #[allow(clippy::too_many_arguments)]
    fn update_category(
        &self,
        id: &str,
        name: &str,
        active: bool,
        is_virtual: bool,
        nitc_group_id: Option<&str>,
        nitc_participant_type: Option<&str>,
        display: &CategoryDisplay,
    ) -> impl Future<Output = Result<()>> + Send;
}
