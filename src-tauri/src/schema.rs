//! Diesel table definitions, matching `migrations/`. The round-trip test in `db`
//! fails if the two disagree.

diesel::table! {
    meta (key) {
        key -> Text,
        value -> Text,
    }
}

diesel::table! {
    transactions (key) {
        key -> Text,
        nordnet_id -> Text,
        depot -> Text,
        trade_date -> Text,
        booking_date -> Text,
        kind -> Text,
        raw_type -> Text,
        name -> Text,
        isin -> Text,
        instrument_type -> Text,
        qty -> BigInt,
        qty_signed -> BigInt,
        total_qty -> Nullable<BigInt>,
        purchase_value -> Nullable<BigInt>,
        verification -> Text,
        amount -> BigInt,
        currency -> Text,
        fees -> BigInt,
        cancelled -> Bool,
        text -> Text,
    }
}

diesel::table! {
    imports (id) {
        id -> Integer,
        file_name -> Text,
        imported_at -> BigInt,
        rows -> Integer,
        added -> Integer,
        updated -> Integer,
    }
}

diesel::table! {
    positivliste (isin) {
        isin -> Text,
        name -> Text,
    }
}

diesel::table! {
    classification_overrides (isin) {
        isin -> Text,
        classification -> Text,
    }
}

diesel::table! {
    depots (depot) {
        depot -> Text,
        kind -> Nullable<Text>,
        label -> Nullable<Text>,
    }
}

diesel::table! {
    manual_prices (isin, year) {
        isin -> Text,
        year -> Integer,
        price -> BigInt,
        note -> Nullable<Text>,
    }
}

diesel::table! {
    manual_fx_rates (currency, year) {
        currency -> Text,
        year -> Integer,
        rate -> BigInt,
    }
}

diesel::table! {
    transfer_costs (tx_key) {
        tx_key -> Text,
        cost -> BigInt,
    }
}

diesel::table! {
    symbols (isin) {
        isin -> Text,
        symbol -> Text,
        exchange -> Text,
        currency -> Text,
        name -> Text,
        manual -> Bool,
    }
}

diesel::table! {
    market_prices (isin, year) {
        isin -> Text,
        year -> Integer,
        price -> BigInt,
        native -> Double,
        currency -> Text,
        fx -> Double,
        date -> Text,
        symbol -> Text,
    }
}

diesel::table! {
    fx_reference (currency, date) {
        currency -> Text,
        date -> Text,
        rate -> BigInt,
    }
}

diesel::table! {
    fx_fetched (currency, year) {
        currency -> Text,
        year -> Integer,
        fetched_at -> BigInt,
    }
}

diesel::table! {
    settings (key) {
        key -> Text,
        value -> Text,
    }
}

diesel::table! {
    chats (id) {
        id -> Text,
        title -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    chat_messages (id) {
        id -> Integer,
        chat_id -> Text,
        body -> Text,
        model -> Nullable<Text>,
        created_at -> BigInt,
    }
}

diesel::table! {
    chat_items (id) {
        id -> Integer,
        chat_id -> Text,
        body -> Text,
        created_at -> BigInt,
    }
}

diesel::table! {
    analyst_changes (id) {
        id -> Integer,
        chat_id -> Text,
        item_id -> Nullable<BigInt>,
        action -> Text,
        before -> Text,
        after -> Nullable<Text>,
        state -> Text,
        created_at -> BigInt,
    }
}
