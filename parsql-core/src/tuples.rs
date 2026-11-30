//! Positional `FromRow` implementations for 1- to 12-element tuples.

#[cfg(any(feature = "tokio-postgres", feature = "sqlite"))]
use crate::error::ParsqlError;
#[cfg(any(feature = "tokio-postgres", feature = "sqlite"))]
use crate::traits::FromRow;

#[cfg(feature = "tokio-postgres")]
macro_rules! impl_pg_tuple_from_row {
    ($(($($idx:tt : $T:ident),+)),+ $(,)?) => {
        $(
            impl<$($T),+> FromRow<tokio_postgres::Row> for ($($T,)+)
            where
                $($T: for<'a> tokio_postgres::types::FromSql<'a>),+
            {
                type Error = ParsqlError;

                #[inline]
                fn from_row(row: &tokio_postgres::Row) -> Result<Self, ParsqlError> {
                    Ok((
                        $(
                            row.try_get($idx).map_err(|e| ParsqlError::ColumnDecode {
                                column: stringify!($idx).to_string(),
                                message: e.to_string(),
                            })?,
                        )+
                    ))
                }
            }
        )+
    };
}

#[cfg(feature = "tokio-postgres")]
impl_pg_tuple_from_row!(
    (0: T0),
    (0: T0, 1: T1),
    (0: T0, 1: T1, 2: T2),
    (0: T0, 1: T1, 2: T2, 3: T3),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9, 10: T10),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9, 10: T10, 11: T11),
);

#[cfg(feature = "sqlite")]
macro_rules! impl_sqlite_tuple_from_row {
    ($(($($idx:tt : $T:ident),+)),+ $(,)?) => {
        $(
            impl<'r, $($T),+> FromRow<rusqlite::Row<'r>> for ($($T,)+)
            where
                $($T: rusqlite::types::FromSql),+
            {
                type Error = ParsqlError;

                #[inline]
                fn from_row(row: &rusqlite::Row<'r>) -> Result<Self, ParsqlError> {
                    Ok((
                        $(
                            row.get($idx).map_err(|e| ParsqlError::ColumnDecode {
                                column: stringify!($idx).to_string(),
                                message: e.to_string(),
                            })?,
                        )+
                    ))
                }
            }
        )+
    };
}

#[cfg(feature = "sqlite")]
impl_sqlite_tuple_from_row!(
    (0: T0),
    (0: T0, 1: T1),
    (0: T0, 1: T1, 2: T2),
    (0: T0, 1: T1, 2: T2, 3: T3),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9, 10: T10),
    (0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9, 10: T10, 11: T11),
);

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use crate::traits::FromRow;

    #[test]
    fn sqlite_tuple_from_row_decodes_positions() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE items (id INTEGER, title TEXT, note TEXT);")
            .unwrap();
        conn.execute(
            "INSERT INTO items (id, title, note) VALUES (42, 'alpha', NULL)",
            [],
        )
        .unwrap();

        let row: (i64, String, Option<String>) = conn
            .query_row("SELECT id, title, note FROM items", [], |r| {
                Ok(<(i64, String, Option<String>) as FromRow<_>>::from_row(r).unwrap())
            })
            .unwrap();
        assert_eq!(row, (42, "alpha".to_string(), None));

        let single: (i64,) = conn
            .query_row("SELECT id FROM items", [], |r| {
                Ok(<(i64,) as FromRow<_>>::from_row(r).unwrap())
            })
            .unwrap();
        assert_eq!(single, (42,));
    }
}
