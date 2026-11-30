#[doc(hidden)]
#[macro_export]
macro_rules! __parsql_deadpool_pg_sql_query {
    ($($tt:tt)*) => {
        $crate::__private::parsql_macros::sql_query_postgres!(@core = $crate::parsql_core, @to_sql = $crate::PgToSql; $($tt)*)
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __parsql_deadpool_pg_sql_exec {
    ($($tt:tt)*) => {
        $crate::__private::parsql_macros::sql_exec_postgres!(@core = $crate::parsql_core, @to_sql = $crate::PgToSql; $($tt)*)
    };
}

pub use crate::{
    __parsql_deadpool_pg_sql_exec as sql_exec, __parsql_deadpool_pg_sql_query as sql_query,
};
pub use parsql_macros::{
    Deletable, FilterablePostgres as Filterable, FromRowPostgres as FromRow, Insertable, Queryable,
    SqlEnum, SqlParamsPostgres as SqlParams, UpdateParamsPostgres as UpdateParams, Updateable,
};
