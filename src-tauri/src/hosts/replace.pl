# Only the compiled-in path is writable. Requests arrive from one verified
# connection, with no path, shell command or executable supplied by the client.
use strict;
use warnings;
use Digest::SHA qw(sha256 sha256_hex);
use Errno qw(ENOENT);
use Fcntl qw(:flock);
use IO::Handle;
use File::Temp ();
use IO::Socket::UNIX;
use Socket qw(SOCK_STREAM AF_INET AF_INET6 inet_pton);
$ENV{PATH}='/usr/bin:/bin';
my $dir='/private/etc';
my $file="$dir/hosts";
my $vault="$dir/.devswitch-backup";
sub valid {
    my ($data)=@_;
    return 1 if $data eq '';
    return 0 unless length($data)<=32768 &&
        $data =~ /\A\n?# BEGIN DEVSWITCH\n([^\x00]*)# END DEVSWITCH\n\z/;
    my $body=$1;
    return 0 if length($body) && $body !~ /\n\z/;
    for my $line (split /\n/,$body) {
        $line =~ s/\r\z//;
        return 0 if $line =~ /\r|(?:BEGIN|END)\s+DEVSWITCH/i;
        $line =~ s/#.*//;
        my @fields=grep { length } split /[ \t]+/,$line;
        next unless @fields;
        my $ip=shift @fields;
        return 0 unless @fields && (inet_pton(AF_INET,$ip) || inet_pton(AF_INET6,$ip));
        for (@fields) {
            s/\.\z//;
            return 0 unless length($_) && length($_)<=253 && /[^0-9.]/;
            for (split /\./,$_,-1) {
                return 0 unless /\A[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?\z/;
            }
        }
    }
    return 1;
}
sub read_bytes {
    open my $in,'<',$_[0] or die;
    local $/;
    return scalar <$in> // '';
}
sub metadata {
    my ($path,$legacy)=@_;
    my @s=lstat($path);
    die unless @s && -f _ && $s[3]==1 && $s[4]==$> && !($s[2]&0022);
    open my $ls,'-|','/bin/ls','-ledn',$path or die;
    scalar <$ls> or die;
    my @acl=<$ls>;
    close $ls or die;
    # A v0.1.0 record has no baseline against which to compare an ACL.
    die if $legacy && @acl;
    return join(':',@s[2,4,5],@acl);
}
sub locked_hosts {
    my ($hash,$permissions)=@_;
    my $legacy=$permissions eq 'legacy';
    my $meta=metadata($file,$legacy);
    die unless $legacy || sha256_hex($meta) eq $permissions;
    open my $lock,'<',$file or die;
    flock($lock,LOCK_EX|LOCK_NB) or die;
    die if -s $file > 8*1024*1024 || (stat $lock)[1]!=(stat $file)[1];
    my $old=read_bytes($file);
    die unless sha256_hex($old) eq $hash;
    return ($lock,$meta,$old);
}
sub vault_exists {
    my @v=lstat($vault);
    return 0 if !@v && $! == ENOENT;
    die unless @v && -d _ && $v[4]==$> && !($v[2]&0077);
    return 1;
}
sub verify_only {
    my ($lock,$meta,$old)=locked_hosts(@_);
    if (vault_exists()) {
        # A dangling symlink or a failed lookup is not proof of cleanup.
        my @previous=lstat("$vault/previous");
        die if @previous || $! != ENOENT;
    }
    die unless metadata($file) eq $meta && (stat $file)[1]==(stat $lock)[1] && read_bytes($file) eq $old;
}
sub replace_block {
    my ($hash,$permissions,$start,$length,$hex)=@_;
    my $block=pack("H*",$hex);
    my ($lock,$meta,$old)=locked_hosts($hash,$permissions);
    my $inode=(stat $lock)[1];
    die unless $start+$length<=length($old);
    die unless valid(substr($old,$start,$length)) && valid($block);
    die if !$length && $start!=length($old);
    if ($start && substr($old,$start-1,1) ne "\n") {
        die if $length && substr($old,$start,1) ne "\n";
        die if length($block) && substr($block,0,1) ne "\n";
        die if !length($block) && $start+$length<length($old) && substr($old,$start+$length,1) ne "\n";
    }
    my $new=$old;
    substr($new,$start,$length)=$block;
    die if length($new)>8*1024*1024;
    umask 0077;
    mkdir($vault,0700) unless -e $vault;
    die unless vault_exists();
    my $tmp=File::Temp->newdir('write-XXXXXXXX',DIR=>$vault,CLEANUP=>1);
    my $copy="$tmp/hosts";
    system('/bin/cp','-p',$file,$copy)==0 or die;
    die unless read_bytes($copy) eq $old && metadata($copy) eq $meta;
    # Never replace a backup left by another operation.
    link($copy,"$vault/previous") or die;
    unlink($copy) or die;
    system('/bin/cp','-p',$file,$copy)==0 or die;
    open my $out,'>',$copy or die;
    print $out $new or die;
    $out->sync or die;
    close $out or die;
    die unless read_bytes($copy) eq $new && metadata($copy) eq $meta;
    die unless metadata($file) eq $meta && (stat $file)[1]==$inode && read_bytes($file) eq $old;
    rename($copy,$file) or die;
    die unless read_bytes($file) eq $new && metadata($file) eq $meta;
    unlink("$vault/previous") or die;
}

# Darwin sys/un.h: SOL_LOCAL, LOCAL_PEERPID. Refuse a substituted listener.
my ($socket_path,$app_pid)=@ARGV;
die unless $socket_path =~ m{\A(/tmp/devswitch-[A-Za-z0-9]+/ipc)\z};
my $peer=IO::Socket::UNIX->new(Type=>SOCK_STREAM,Peer=>$1) or die;
my $pid=getsockopt($peer,0,2);
die unless defined($pid) && unpack("i",$pid)==$app_pid;
$peer->autoflush(1);
print $peer "R" or die;
# EOF also covers abrupt GUI termination. No reconnection or daemon.
while (defined(my $line=<$peer>)) {
    if ($line eq "ping\n") { print $peer "R" or last; next; }
    if ($line eq "permissions\n") {
        my $digest=eval { sha256(metadata($file)) };
        print $peer (defined($digest) ? "Y".pack("N",$$).$digest : "N") or last;
        next;
    }
    if ($line =~ /\Averify ([a-f0-9]{64}) ([a-f0-9]{64}|legacy)\n\z/) {
        my $ok=eval { verify_only($1,$2); 1 };
        print $peer ($ok ? "Y" : "N") or last;
        next;
    }
    last unless $line =~ s/^([0-9]{1,10}) // && $1 == $$;
    last unless length($line)<=65700 &&
        $line =~ /\A([a-f0-9]{64}) ([a-f0-9]{64}) ([0-9]{1,8}) ([0-9]{1,8}) ([a-f0-9]*)\n\z/;
    my @request=($1,$2,$3,$4,$5);
    last if length($request[4])>65536 || length($request[4])%2;
    my $ok=eval { replace_block(@request); 1 };
    print $peer ($ok ? "Y" : "N") or last;
}
