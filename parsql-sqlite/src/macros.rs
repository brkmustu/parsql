#[doc(hidden)]
#[macro_export]
macro_rules! __parsql_sqlite_sql_query {
    ($($tt:tt)*) => {
        $crate::__private::parsql_macros::sql_query_sqlite!(@core = $crate::parsql_core, @to_sql = $crate::SqliteToSql; $($tt)*)
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __parsql_sqlite_sql_exec {
    ($($tt:tt)*) => {
        $crate::__private::parsql_macros::sql_exec_sqlite!(@core = $crate::parsql_core, @to_sql = $crate::SqliteToSql; $($tt)*)
    };
}

pub use crate::{__parsql_sqlite_sql_exec as sql_exec, __parsql_sqlite_sql_query as sql_query};
pub use parsql_macros::{
    Deletable, FilterableSqlite as Filterable, FromRowSqlite as FromRow, Insertable, Queryable,
    SqlEnum, SqlParamsSqlite as SqlParams, UpdateParamsSqlite as UpdateParams, Updateable,
};
