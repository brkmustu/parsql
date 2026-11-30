//! Core dialect-parameterized query and mapping traits.

use std::fmt;
use std::ops::Deref;

use crate::dialect::Dialect;
use crate::error::ParsqlResult;

/// Type-erased holder for an owned, converted, or serialized SQL parameter value.
pub trait ParamHolder<Param: ?Sized> {
    /// Borrows the stored value as a `&Param` trait object.
    fn as_param(&self) -> &Param;
}

/// Zero-`unsafe` wrapper holding an owned parameter value `V` together with a projection to `&Param`.
pub struct BoxedParam<V, Param: ?Sized> {
    value: V,
    project: fn(&V) -> &Param,
}

impl<V, Param: ?Sized> BoxedParam<V, Param> {
    /// Creates a new [`BoxedParam`] storing `value` and a function pointer `project` producing `&Param`.
    #[inline]
    pub fn new(value: V, project: fn(&V) -> &Param) -> Self {
        Self { value, project }
    }
}

impl<V, Param: ?Sized> ParamHolder<Param> for BoxedParam<V, Param> {
    #[inline]
    fn as_param(&self) -> &Param {
        (self.project)(&self.value)
    }
}

/// Either a zero-copy borrowed `&Param` reference or an owned converted/serialized parameter.
pub enum ParamVal<'a, Param: ?Sized> {
    /// Direct borrowed reference to a struct field or expression.
    Ref(&'a Param),
    /// Heap-owned converted or JSON-serialized value.
    Owned(Box<dyn ParamHolder<Param> + Send + Sync + 'a>),
}

impl<'a, Param: ?Sized> ParamVal<'a, Param> {
    /// Borrows the inner value as `&Param`.
    #[inline]
    #[must_use]
    pub fn as_param(&self) -> &Param {
        match self {
            Self::Ref(r) => r,
            Self::Owned(b) => b.as_param(),
        }
    }
}

/// Contiguous view over ordered SQL parameter references.
///
/// Zero-cost [`ParamRefs::Slice`] for stack-backed `Params`, falling back to [`ParamRefs::Owned`]
/// when any parameter required heap conversion/serialization (such as `#[column(json)]`).
pub enum ParamRefs<'b, Param: ?Sized> {
    /// Zero-allocation slice pointing into stack-backed arrays or borrowed vectors.
    Slice(&'b [&'b Param]),
    /// Materialized slice of references pointing into owned parameter storage.
    Owned(Vec<&'b Param>),
}

impl<'b, Param: ?Sized> ParamRefs<'b, Param> {
    /// Returns a contiguous slice of parameter trait-object references.
    #[inline]
    #[must_use]
    pub fn as_slice(&self) -> &[&'b Param] {
        match self {
            Self::Slice(slice) => slice,
            Self::Owned(vec) => vec.as_slice(),
        }
    }

    /// Returns the number of parameter references.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.as_slice().len()
    }

    /// Returns `true` if there are no parameters.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<'b, Param: ?Sized> Deref for ParamRefs<'b, Param> {
    type Target = [&'b Param];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl<'b, Param: ?Sized> AsRef<[&'b Param]> for ParamRefs<'b, Param> {
    #[inline]
    fn as_ref(&self) -> &[&'b Param] {
        self.as_slice()
    }
}

impl<Param: ?Sized> fmt::Debug for ParamRefs<'_, Param> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParamRefs")
            .field("len", &self.len())
            .finish()
    }
}

/// Stack-backed ordered SQL parameter references (zero heap allocation up to 16 parameters),
/// with automatic fallbacks for larger or serialized/transformed parameter lists.
pub enum Params<'a, Param: ?Sized> {
    /// Zero parameters.
    Empty,
    /// 1 parameter stored inline on the stack.
    N1([&'a Param; 1]),
    /// 2 parameters stored inline on the stack.
    N2([&'a Param; 2]),
    /// 3 parameters stored inline on the stack.
    N3([&'a Param; 3]),
    /// 4 parameters stored inline on the stack.
    N4([&'a Param; 4]),
    /// 5 parameters stored inline on the stack.
    N5([&'a Param; 5]),
    /// 6 parameters stored inline on the stack.
    N6([&'a Param; 6]),
    /// 7 parameters stored inline on the stack.
    N7([&'a Param; 7]),
    /// 8 parameters stored inline on the stack.
    N8([&'a Param; 8]),
    /// 9 parameters stored inline on the stack.
    N9([&'a Param; 9]),
    /// 10 parameters stored inline on the stack.
    N10([&'a Param; 10]),
    /// 11 parameters stored inline on the stack.
    N11([&'a Param; 11]),
    /// 12 parameters stored inline on the stack.
    N12([&'a Param; 12]),
    /// 13 parameters stored inline on the stack.
    N13([&'a Param; 13]),
    /// 14 parameters stored inline on the stack.
    N14([&'a Param; 14]),
    /// 15 parameters stored inline on the stack.
    N15([&'a Param; 15]),
    /// 16 parameters stored inline on the stack.
    N16([&'a Param; 16]),
    /// Heap-allocated fallback for queries with more than 16 borrowed parameters.
    Heap(Vec<&'a Param>),
    /// Mixed borrowed and owned (converted/serialized) parameter values.
    Owned(Vec<ParamVal<'a, Param>>),
}

impl<'a, Param: ?Sized> Default for Params<'a, Param> {
    #[inline]
    fn default() -> Self {
        Self::Empty
    }
}

impl<'a, Param: ?Sized> Params<'a, Param> {
    /// Borrows the parameters as a contiguous [`ParamRefs`] slice view.
    #[inline]
    #[must_use]
    pub fn as_refs(&self) -> ParamRefs<'_, Param> {
        match self {
            Self::Empty => ParamRefs::Slice(&[]),
            Self::N1(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N2(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N3(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N4(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N5(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N6(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N7(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N8(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N9(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N10(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N11(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N12(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N13(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N14(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N15(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::N16(arr) => ParamRefs::Slice(arr.as_slice()),
            Self::Heap(vec) => ParamRefs::Slice(vec.as_slice()),
            Self::Owned(vals) => ParamRefs::Owned(vals.iter().map(ParamVal::as_param).collect()),
        }
    }

    /// Returns the number of parameters.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::N1(_) => 1,
            Self::N2(_) => 2,
            Self::N3(_) => 3,
            Self::N4(_) => 4,
            Self::N5(_) => 5,
            Self::N6(_) => 6,
            Self::N7(_) => 7,
            Self::N8(_) => 8,
            Self::N9(_) => 9,
            Self::N10(_) => 10,
            Self::N11(_) => 11,
            Self::N12(_) => 12,
            Self::N13(_) => 13,
            Self::N14(_) => 14,
            Self::N15(_) => 15,
            Self::N16(_) => 16,
            Self::Heap(vec) => vec.len(),
            Self::Owned(vals) => vals.len(),
        }
    }

    /// Returns `true` if there are no parameters.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<'a, Param: ?Sized> From<Vec<&'a Param>> for Params<'a, Param> {
    #[inline]
    fn from(vec: Vec<&'a Param>) -> Self {
        if vec.is_empty() {
            Self::Empty
        } else {
            Self::Heap(vec)
        }
    }
}

impl<Param: ?Sized> fmt::Debug for Params<'_, Param> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Params")
            .field("len", &self.len())
            .field("heap", &matches!(self, Self::Heap(_) | Self::Owned(_)))
            .finish()
    }
}

/// Reusable accumulator for multi-row batch parameter lists (`insert_many`).
///
/// Preserves the zero-intermediate-allocation fast path when all rows bind borrowed `&Param`
/// references, and transparently handles rows with owned/JSON/converted parameters.
pub struct ParamBatch<'a, Param: ?Sized> {
    refs: Vec<&'a Param>,
    owned: Vec<ParamVal<'a, Param>>,
}

impl<'a, Param: ?Sized> Default for ParamBatch<'a, Param> {
    #[inline]
    fn default() -> Self {
        Self::with_capacity(0)
    }
}

impl<'a, Param: ?Sized> ParamBatch<'a, Param> {
    /// Creates an empty [`ParamBatch`] preallocated for `cap` parameters.
    #[inline]
    #[must_use]
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            refs: Vec::with_capacity(cap),
            owned: Vec::new(),
        }
    }

    /// Appends a borrowed `&Param` reference in positional order.
    #[inline]
    pub fn push_ref(&mut self, param: &'a Param) {
        if self.owned.is_empty() {
            self.refs.push(param);
        } else {
            self.owned.push(ParamVal::Ref(param));
        }
    }

    /// Appends an owned converted/serialized parameter holder in positional order.
    #[inline]
    pub fn push_owned(&mut self, param: Box<dyn ParamHolder<Param> + Send + Sync + 'a>) {
        if self.owned.is_empty() && !self.refs.is_empty() {
            self.owned.reserve(self.refs.len() + 1);
            self.owned.extend(self.refs.drain(..).map(ParamVal::Ref));
        }
        self.owned.push(ParamVal::Owned(param));
    }

    /// Borrows all accumulated parameters as a contiguous [`ParamRefs`] slice view.
    #[inline]
    #[must_use]
    pub fn as_refs(&self) -> ParamRefs<'_, Param> {
        if self.owned.is_empty() {
            ParamRefs::Slice(self.refs.as_slice())
        } else {
            ParamRefs::Owned(self.owned.iter().map(ParamVal::as_param).collect())
        }
    }

    /// Returns the total number of accumulated parameters.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        if self.owned.is_empty() {
            self.refs.len()
        } else {
            self.owned.len()
        }
    }

    /// Returns `true` if no parameters have been appended.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<Param: ?Sized> fmt::Debug for ParamBatch<'_, Param> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParamBatch")
            .field("len", &self.len())
            .finish()
    }
}

/// Static `SELECT` query bound to a specific [`Dialect`] and result type.
pub trait SqlQuery<D: Dialect> {
    /// Row type produced by executing this query.
    type Result;

    /// Compile-time SQL string for dialect `D`.
    const SQL: &'static str;

    /// Returns the static SQL string for this query.
    fn query() -> &'static str {
        Self::SQL
    }
}

/// Static `INSERT`, `UPDATE`, or `DELETE` command bound to a specific [`Dialect`].
pub trait SqlCommand<D: Dialect> {
    /// Compile-time SQL string for dialect `D`.
    const SQL: &'static str;

    /// Returns the static SQL string for this command.
    fn query() -> &'static str {
        Self::SQL
    }
}

/// Metadata for static `INSERT` commands, enabling multi-row batch inserts (`insert_many`).
pub trait SqlInsert<D: Dialect>: SqlCommand<D> {
    /// Pre-quoted target table SQL fragment (e.g. `"users"` or `"public"."users"`).
    const TABLE_SQL: &'static str;

    /// Unquoted column names in struct field order.
    const COLUMNS: &'static [&'static str];

    /// Optional `ON CONFLICT ...` clause (without leading space).
    const ON_CONFLICT_SQL: Option<&'static str> = None;

    /// Optional `RETURNING ...` clause (without leading space).
    const RETURNING_SQL: Option<&'static str> = None;
}

/// Runtime dynamic `SELECT` query with optional filters, sorting, and pagination.
pub trait DynamicQuery<D: Dialect, Param: ?Sized> {
    /// Row type produced by executing this query.
    type Result;

    /// Builds the parameterized `SELECT` SQL string and ordered parameter references.
    fn build_query(&self) -> ParsqlResult<(String, Vec<&Param>)>;

    /// Builds a parameterized `SELECT COUNT(*)` SQL string (ignoring sorting and pagination)
    /// and its ordered parameter references.
    fn build_count_query(&self) -> ParsqlResult<(String, Vec<&Param>)>;

    /// Builds a parameterized `SELECT 1 ... LIMIT 1` SQL string (ignoring sorting and pagination)
    /// and its ordered parameter references.
    fn build_exists_query(&self) -> ParsqlResult<(String, Vec<&Param>)>;
}

/// Converts a backend database row into a typed Rust struct.
pub trait FromRow<Row>: Sized {
    /// Error type produced if row decoding fails.
    type Error;

    /// Maps `row` into `Self`.
    fn from_row(row: &Row) -> std::result::Result<Self, Self::Error>;
}

/// Exposes the ordered, quoted column list generated by `#[derive(FromRow)]`.
pub trait HasColumns {
    /// Comma-separated quoted column list (for example, `"\"id\", \"name\""`).
    const COLUMNS: &'static str;

    /// Unquoted database column names in struct field order.
    const COLUMN_NAMES: &'static [&'static str];
}

/// Converts borrowed or owned SQL parameter values into `'static` owned values
/// (for example, when sending inline queries across `tokio::task::spawn_blocking`).
pub trait IntoOwnedParam {
    /// `'static` owned representation of this parameter.
    type Owned: 'static;

    /// Converts `self` into its `'static` owned representation.
    fn into_owned_param(self) -> Self::Owned;
}

impl IntoOwnedParam for String {
    type Owned = Self;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        self
    }
}

impl IntoOwnedParam for &str {
    type Owned = String;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        self.to_owned()
    }
}

impl IntoOwnedParam for &&str {
    type Owned = String;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        (*self).to_owned()
    }
}

impl IntoOwnedParam for &String {
    type Owned = String;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        self.clone()
    }
}

impl IntoOwnedParam for std::borrow::Cow<'_, str> {
    type Owned = String;

    #[inline]
    fn into_owned_param(self) -> String {
        self.into_owned()
    }
}

impl IntoOwnedParam for Vec<u8> {
    type Owned = Self;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        self
    }
}

impl IntoOwnedParam for &[u8] {
    type Owned = Vec<u8>;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        self.to_vec()
    }
}

impl IntoOwnedParam for &&[u8] {
    type Owned = Vec<u8>;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        (*self).to_vec()
    }
}

impl IntoOwnedParam for &Vec<u8> {
    type Owned = Vec<u8>;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        self.clone()
    }
}

impl IntoOwnedParam for std::borrow::Cow<'_, [u8]> {
    type Owned = Vec<u8>;

    #[inline]
    fn into_owned_param(self) -> Vec<u8> {
        self.into_owned()
    }
}

macro_rules! impl_into_owned_copy {
    ($($t:ty),* $(,)?) => {
        $(
            impl IntoOwnedParam for $t {
                type Owned = Self;

                #[inline]
                fn into_owned_param(self) -> Self::Owned {
                    self
                }
            }

            impl IntoOwnedParam for &$t {
                type Owned = $t;

                #[inline]
                fn into_owned_param(self) -> Self::Owned {
                    *self
                }
            }
        )*
    };
}

impl_into_owned_copy!(bool, i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64);

impl<T: IntoOwnedParam> IntoOwnedParam for Option<T> {
    type Owned = Option<T::Owned>;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        self.map(IntoOwnedParam::into_owned_param)
    }
}

impl<'a, T> IntoOwnedParam for &'a Option<T>
where
    &'a T: IntoOwnedParam,
{
    type Owned = Option<<&'a T as IntoOwnedParam>::Owned>;

    #[inline]
    fn into_owned_param(self) -> Self::Owned {
        self.as_ref().map(IntoOwnedParam::into_owned_param)
    }
}

fn push_params_into_batch<'a, Param: ?Sized>(
    params: Params<'a, Param>,
    out: &mut ParamBatch<'a, Param>,
) {
    match params {
        Params::Empty => {}
        Params::N1(arr) => out.push_ref(arr[0]),
        Params::N2(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N3(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N4(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N5(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N6(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N7(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N8(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N9(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N10(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N11(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N12(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N13(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N14(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N15(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::N16(arr) => {
            for p in arr {
                out.push_ref(p);
            }
        }
        Params::Heap(vec) => {
            for p in vec {
                out.push_ref(p);
            }
        }
        Params::Owned(vals) => {
            for val in vals {
                match val {
                    ParamVal::Ref(r) => out.push_ref(r),
                    ParamVal::Owned(b) => out.push_owned(b),
                }
            }
        }
    }
}

/// Provides ordered parameter references for queries and `INSERT`/`DELETE` commands.
pub trait SqlParams<Param: ?Sized> {
    /// Returns parameter references in placeholder order (stack-allocated up to 16 params).
    fn params(&self) -> ParsqlResult<Params<'_, Param>>;

    /// Appends ordered parameter references into `out` without allocating an intermediate container.
    #[inline]
    fn write_params<'a>(&'a self, out: &mut ParamBatch<'a, Param>) -> ParsqlResult<()>
    where
        Param: 'a,
    {
        let params = self.params()?;
        push_params_into_batch(params, out);
        Ok(())
    }
}

/// Provides ordered parameter references for `UPDATE` commands (`SET` then `WHERE`).
pub trait UpdateParams<Param: ?Sized> {
    /// Returns parameter references in `SET` followed by `WHERE` order (stack-allocated up to 16 params).
    fn params(&self) -> ParsqlResult<Params<'_, Param>>;

    /// Appends ordered parameter references into `out` without allocating an intermediate container.
    #[inline]
    fn write_params<'a>(&'a self, out: &mut ParamBatch<'a, Param>) -> ParsqlResult<()>
    where
        Param: 'a,
    {
        let params = self.params()?;
        push_params_into_batch(params, out);
        Ok(())
    }
}
