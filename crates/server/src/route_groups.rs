//! Every route group, each route behind its own guard. `app::api_routes` adds them to the
//! `OpenAPI` document, so the router and the document list the same routes.

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::{Extension, middleware};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::access::{ApiRoute, CallRoute, DriveRoute, JobRoute, NotesRoute, SettingsRoute};
use crate::app::{AppState, guarded};
use crate::guard::guard;
use crate::routes::drive_token;
use crate::routes::{
    call_captions, calls, debug_bundle, health, jobs, journey, observations, pipeline_sweep,
    reminders, search, session_stop, settings, source_pause, sources, stt_proxy, tray_summary,
};
use crate::routes::{
    export, meeting_notes, meeting_reprocess, meeting_writes, meetings, notes, owner_notes,
    owner_settings,
};
use crate::routes::{people, speakers};

fn intake_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(ApiRoute::Health, routes!(health::health)))
        .merge(guarded(
            ApiRoute::PutObservation,
            routes!(observations::put_observation),
        ))
        .merge(guarded(ApiRoute::Search, routes!(search::search)))
        .merge(
            OpenApiRouter::new()
                .routes(routes!(stt_proxy::deepgram_listen))
                // An audio file is larger than axum's 2 MiB default.
                .layer(DefaultBodyLimit::max(stt_proxy::MAX_BODY_BYTES))
                .layer(Extension(Arc::new(stt_proxy::SttProxyLimits::default())))
                .route_layer(middleware::from_fn_with_state(ApiRoute::SttDeepgram, guard)),
        )
        .merge(guarded(
            ApiRoute::Drive(DriveRoute::Token),
            routes!(drive_token::drive_token),
        ))
}

fn job_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::Jobs(JobRoute::List),
            routes!(jobs::list_jobs),
        ))
        .merge(guarded(
            ApiRoute::Jobs(JobRoute::Transitions),
            routes!(jobs::job_transitions),
        ))
        .merge(guarded(
            ApiRoute::Jobs(JobRoute::Retry),
            routes!(jobs::retry_job),
        ))
        .merge(guarded(
            ApiRoute::Jobs(JobRoute::Sweep),
            routes!(pipeline_sweep::pipeline_sweep),
        ))
        .merge(guarded(ApiRoute::Journey, routes!(journey::journey)))
        .merge(guarded(
            ApiRoute::DebugBundle,
            routes!(debug_bundle::debug_bundle),
        ))
}

fn call_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::Calls(CallRoute::Live),
            routes!(calls::live_calls),
        ))
        .merge(guarded(
            ApiRoute::Calls(CallRoute::Recent),
            routes!(calls::recent_calls),
        ))
        .merge(guarded(
            ApiRoute::TraySummary,
            routes!(tray_summary::tray_summary),
        ))
        .merge(guarded(
            ApiRoute::Calls(CallRoute::Transitions),
            routes!(calls::call_transitions),
        ))
        .merge(guarded(
            ApiRoute::Calls(CallRoute::Captions),
            routes!(call_captions::call_captions),
        ))
        .merge(guarded(
            ApiRoute::Calls(CallRoute::Stop),
            routes!(calls::stop_call),
        ))
        .merge(guarded(
            ApiRoute::Calls(CallRoute::StopSession),
            routes!(session_stop::stop_session),
        ))
}

fn source_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::SourceHealth,
            routes!(sources::sources_health),
        ))
        .merge(guarded(
            ApiRoute::SourceConnections,
            routes!(sources::source_connections),
        ))
        .merge(guarded(
            ApiRoute::PutReaderState,
            routes!(sources::put_reader_state),
        ))
        .merge(guarded(
            ApiRoute::PauseSource,
            routes!(source_pause::pause_source),
        ))
        .merge(guarded(
            ApiRoute::ResumeSource,
            routes!(source_pause::resume_source),
        ))
}

fn settings_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::Settings(SettingsRoute::GetNotes),
            routes!(settings::get_notes),
        ))
        .merge(guarded(
            ApiRoute::Settings(SettingsRoute::PutNotes),
            routes!(settings::put_notes),
        ))
        .merge(guarded(
            ApiRoute::Settings(SettingsRoute::AgentsHealth),
            routes!(settings::agents_health),
        ))
        .merge(owner_settings::routes())
        .merge(crate::routes::api_keys::routes())
}

fn reminder_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::DueReminders,
            routes!(reminders::due_reminders),
        ))
        .merge(guarded(
            ApiRoute::ClaimReminder,
            routes!(reminders::claim_reminder),
        ))
        .merge(guarded(
            ApiRoute::ReminderOutcome,
            routes!(reminders::report_reminder_outcome),
        ))
}

fn ask_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(ApiRoute::Mcp, routes!(crate::mcp::server::mcp)))
        .merge(guarded(
            ApiRoute::CreateChat,
            routes!(crate::routes::ask::create_chat),
        ))
        .merge(guarded(
            ApiRoute::ListChats,
            routes!(crate::routes::ask::list_chats),
        ))
        .merge(guarded(
            ApiRoute::ChatHistory,
            routes!(crate::routes::ask::chat_history),
        ))
        .merge(guarded(
            ApiRoute::DeleteChat,
            routes!(crate::routes::ask::delete_chat),
        ))
        .merge(guarded(
            ApiRoute::StartChatTurn,
            routes!(crate::routes::ask::start_turn),
        ))
        .merge(guarded(
            ApiRoute::StopChatTurn,
            routes!(crate::routes::ask::stop_turn),
        ))
}

fn people_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(ApiRoute::ListPeople, routes!(people::get_people)))
        .merge(guarded(
            ApiRoute::CreatePerson,
            routes!(people::post_person),
        ))
        .merge(guarded(
            ApiRoute::RenamePerson,
            routes!(people::patch_person),
        ))
        .merge(guarded(
            ApiRoute::DeletePerson,
            routes!(people::delete_person_route),
        ))
        .merge(guarded(
            ApiRoute::MeetingSpeakers,
            routes!(speakers::meeting_speakers),
        ))
        .merge(guarded(
            ApiRoute::AssignSpeaker,
            routes!(speakers::assign_meeting_speaker),
        ))
        .merge(guarded(
            ApiRoute::MarkSpeakerUnknown,
            routes!(speakers::mark_meeting_speaker_unknown),
        ))
        .merge(guarded(
            ApiRoute::MergeSpeakers,
            routes!(speakers::merge_meeting_speakers),
        ))
        .merge(guarded(
            ApiRoute::ForgetVoice,
            routes!(people::delete_person_voice),
        ))
}

fn media_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::CallMedia,
            routes!(crate::media::routes::call_media),
        ))
        .merge(guarded(
            ApiRoute::MediaPurgeDue,
            routes!(crate::media::purge_routes::media_purge_due),
        ))
        .merge(guarded(
            ApiRoute::MediaPurgeKept,
            routes!(crate::media::purge_routes::media_purge_kept),
        ))
        .merge(crate::drive_stream::routes())
}

fn backup_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::CreateBackup,
            routes!(crate::routes::backups::create_backup),
        ))
        .merge(guarded(
            ApiRoute::VerifyBackup,
            routes!(crate::routes::backups::verify_backup),
        ))
        .merge(guarded(
            ApiRoute::ListBackups,
            routes!(crate::routes::backups::list_backups),
        ))
        .merge(guarded(
            ApiRoute::GetBackup,
            routes!(crate::routes::backups::get_backup),
        ))
}

fn library_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::ListMeetings,
            routes!(meetings::list_meetings),
        ))
        .merge(guarded(
            ApiRoute::GetMeeting,
            routes!(meetings::get_meeting),
        ))
        .merge(guarded(
            ApiRoute::MeetingByCallFolder,
            routes!(meetings::meeting_by_call_folder),
        ))
        .merge(guarded(
            ApiRoute::MeetingTranscript,
            routes!(meetings::meeting_transcript),
        ))
        .merge(guarded(
            ApiRoute::ImportedRecording,
            routes!(crate::routes::imported_recording::imported_recording),
        ))
        .merge(guarded(
            ApiRoute::DeleteMeeting,
            routes!(meeting_writes::delete_meeting),
        ))
        .merge(guarded(
            ApiRoute::RestoreMeeting,
            routes!(meeting_writes::restore_meeting),
        ))
        .merge(guarded(
            ApiRoute::RenameMeeting,
            routes!(meeting_writes::rename_meeting),
        ))
        .merge(guarded(
            ApiRoute::ReprocessMeeting,
            routes!(meeting_reprocess::reprocess_meeting),
        ))
        .merge(guarded(ApiRoute::GetMeetingNote, routes!(notes::get_note)))
        .merge(guarded(
            ApiRoute::Notes(NotesRoute::GetMeetingNotes),
            routes!(meeting_notes::get_meeting_notes),
        ))
        .merge(guarded(
            ApiRoute::EditMeetingNote,
            routes!(notes::edit_note),
        ))
        .merge(owner_notes::routes())
        .merge(guarded(
            ApiRoute::ExportMeetingNote,
            routes!(export::export_note),
        ))
}

/// Every route the server serves.
pub(crate) fn all() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(backup_routes())
        .merge(media_routes())
        .merge(intake_routes())
        .merge(job_routes())
        .merge(call_routes())
        .merge(source_routes())
        .merge(settings_routes())
        .merge(reminder_routes())
        .merge(ask_routes())
        .merge(people_routes())
        .merge(library_routes())
        .merge(crate::routes::google_routes::routes())
}
