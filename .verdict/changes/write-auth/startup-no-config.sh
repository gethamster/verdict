#!/bin/sh
# With neither OSS_VERDICT_CREDENTIALS nor OSS_VERDICT_AUTH=none the server
# refuses to start and says how to configure it. Any other OSS_VERDICT_AUTH
# value is not "none".
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
refuses no-config && says no-config 'OSS_VERDICT_CREDENTIALS|OSS_VERDICT_AUTH' "names the setting to make"
refuses auth-empty OSS_VERDICT_AUTH= && says auth-empty 'OSS_VERDICT_CREDENTIALS|OSS_VERDICT_AUTH' "names the setting to make"
refuses auth-off OSS_VERDICT_AUTH=off && says auth-off 'OSS_VERDICT_CREDENTIALS|OSS_VERDICT_AUTH' "names the setting to make"
finish
