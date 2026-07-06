use axum::{
    Json, Router, extract::{Path, Request, State}, http::{StatusCode, request}, middleware::{self, Next}, response::Response, routing::{get, post},
};
use axum_extra::extract::cookie::{Cookie, CookieJar};
use bcrypt::{hash, verify, DEFAULT_COST};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool, postgres::PgPoolOptions};
use std::time::{SystemTime, UNIX_EPOCH};

const JWT_SECRET: &[u8] = b"change_this_to_an_env_var_secret";

#[tokio::main]
async fn main() {
    let db = String::from("postgres://postgres:2026istheyear@localhost:5432/rust_crud");
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&db)
        .await
        .expect("failed to create pool");
    sqlx::query("drop table if exists _sqlx_migrations")
    .execute(&pool)
    .await
    .ok();
    sqlx::migrate!().run(&pool).await.expect("failed to migrate");

    let public_route=Router::new()
    .route("/", get(root))
    .route("/login", post(login))
    .route("/signup",post(signup));



    let protected_routes=Router::new()
    .route("/users", post(create_user).get(list_users))
    .route("/users/{id}",get(get_user).put(update_user).delete(delete_user))
    .route_layer(middleware::from_fn(auth_middleware));


    let app=Router::new()
    .merge(public_route)
    .merge(protected_routes)
    .with_state(pool);

    let listener = tokio::net::TcpListener::bind("0.0.0.0:8000").await.unwrap();
    println!("Server is running");
    axum::serve(listener, app).await.unwrap();
}

async fn root() -> &'static str {
    "Welcome broo!"
}

#[derive(Serialize, FromRow)]
struct User {
    id: i32,
    name: String,
    email: String,
}

#[derive(Serialize, Deserialize)]
struct UserPayload {
    name: String,
    email: String,
}

#[derive(Serialize, Deserialize)]
struct Claims {
    sub: i32,
    exp: usize,
}

async fn list_users(State(pool): State<PgPool>) -> Result<Json<Vec<User>>, StatusCode> {
    sqlx::query_as::<_, User>("select id, name, email from users")
        .fetch_all(&pool)
        .await
        .map(Json)
        .map_err(|e| {
            eprintln!("Db error:{:?}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    )
}

async fn create_user(
    State(pool): State<PgPool>,
    Json(payload): Json<UserPayload>,
) -> Result<(StatusCode, Json<User>), StatusCode> {
    let user = sqlx::query_as::<_, User>(
        "insert into users (name, email) values ($1, $2) returning id, name, email",
    )
    .bind(payload.name)
    .bind(payload.email)
    .fetch_one(&pool)
    .await;

    match user {
        Ok(u) => Ok((StatusCode::CREATED, Json(u))),
        Err(e) => {
            eprintln!("database error:{}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn get_user(State(pool): State<PgPool>, Path(id): Path<i32>) -> Result<Json<User>, StatusCode> {
    let user = sqlx::query_as::<_, User>("select id, name, email from users where id=$1")
        .bind(id)
        .fetch_one(&pool)
        .await;
    match user {
        Ok(u) => Ok(Json(u)),
        Err(e) => {
            eprintln!("Database error:{}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn delete_user(
    State(pool): State<PgPool>,
    Path(id): Path<i32>,
) -> Result<(StatusCode, Json<User>), StatusCode> {
    let user = sqlx::query_as::<_, User>(
        "delete from users where id=$1 returning id, name, email",
    )
    .bind(id)
    .fetch_optional(&pool)
    .await;

    match user {
        Ok(Some(u)) => Ok((StatusCode::OK, Json(u))),
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Err(e) => {
            eprintln!("Database error:{}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn update_user(
    State(pool): State<PgPool>,
    Path(id): Path<i32>,
    Json(payload): Json<UserPayload>,
) -> Result<Json<User>, StatusCode> {
    let user = sqlx::query_as::<_, User>(
        "update users set name=$1, email=$2 where id=$3 returning id, name, email",
    )
    .bind(payload.name)
    .bind(payload.email)
    .bind(id)
    .fetch_one(&pool)
    .await;

    match user {
        Ok(u) => Ok(Json(u)),
        Err(e) => {
            eprintln!("Database error :{}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

//  AUTH 

#[derive(Deserialize)]
struct SignupPayload {
    name: String,
    email: String,
    password: String,
}

#[derive(Deserialize)]
struct LoginPayload {
    email: String,
    password: String,
}

#[derive(FromRow)]
struct UserWithPassword {
    id: i32,
    name: String,
    email: String,
    password_hash: String,
}

async fn signup(
    State(pool): State<PgPool>,
    Json(payload): Json<SignupPayload>,
) -> Result<(StatusCode, Json<User>), StatusCode> {
    let hashed = hash(payload.password, DEFAULT_COST).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let user = sqlx::query_as::<_, User>(
        "insert into users (name, email, password_hash) values ($1, $2, $3) returning id, name, email",
    )
    .bind(payload.name)
    .bind(payload.email)
    .bind(hashed)
    .fetch_one(&pool)
    .await;

    match user {
        Ok(u) => Ok((StatusCode::CREATED, Json(u))),
        Err(e) => {
            eprintln!("signup error:{}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn login(
    State(pool): State<PgPool>,
    jar: CookieJar,
    Json(payload): Json<LoginPayload>,
) -> Result<(CookieJar, Json<User>), StatusCode> {
    let user = sqlx::query_as::<_, UserWithPassword>(
        "select id, name, email, password_hash from users where email=$1",
    )
    .bind(&payload.email)
    .fetch_optional(&pool)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .ok_or(StatusCode::UNAUTHORIZED)?;

    let valid = verify(&payload.password, &user.password_hash).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !valid {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as usize
        + 60 * 60 * 24 * 7; // 7 days

    let claims = Claims { sub: user.id, exp };
    let token = encode(&Header::default(), &claims, &EncodingKey::from_secret(JWT_SECRET))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let cookie = Cookie::build(("token", token))
        .http_only(true)
        .path("/")
        .same_site(axum_extra::extract::cookie::SameSite::Lax)
        .build();

    let jar = jar.add(cookie);

    Ok((
        jar,
        Json(User {
            id: user.id,
            name: user.name,
            email: user.email,
        }),
    ))
}

async fn auth_middleware(jar: CookieJar , request:Request , next:Next)->Result<Response ,  StatusCode>{
    let cookie=jar.get("token").ok_or(StatusCode::UNAUTHORIZED)?;
    let token_str=cookie.value();

    let _token_data=decode::<Claims>(
        token_str,
        &DecodingKey::from_secret(JWT_SECRET),
        &Validation::default()
    ).map_err(|_|  StatusCode::UNAUTHORIZED)?;
    println!("----middle ware----");
    Ok(next.run(request).await)

}

