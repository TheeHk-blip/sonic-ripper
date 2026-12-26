use super::*;

pub async fn run_fix_tags(host: HostRef, args: FixTagsArgs) -> AppResult<()> {
    let result = fix_artist_folder(
        host,
        FixTagsRequest {
            folder: args.folder.to_string_lossy().into_owned(),
            artist_name: args.artist,
            dry_run: args.dry_run,
            offline: args.offline,
            refresh_index: !args.no_refresh_index,
            strict: args.strict,
            force_ytm: args.force_ytm,
            workers: args.workers,
        },
    )
    .await?;

    if args.json {
        let out = serde_json::to_string_pretty(&result)
            .map_err(|e| AppError::Other(format!("Failed to serialize result JSON: {e}")))?;
        println!("{out}");
    } else {
        print_fix_tags_summary(&result);
    }

    Ok(())
}
