#!/usr/bin/env ruby
# Revokes the development certificates that Xcode made with an App Store
# Connect API key. The TestFlight workflow runs it before and after the
# archive.
#
# Why: on a runner that starts empty, `xcodebuild -allowProvisioningUpdates`
# with a key makes a new Apple Development certificate every run, and its
# private key is gone with the runner. Apple allows only a few per account;
# once they are used up the archive fails with "Choose a certificate to
# revoke".
#
# Only certificates named "Created via API" go: the ones a person made in
# Xcode or on developer.apple.com carry that person's name and stay, and so
# do the distribution certificates. A Mac that signs with the same kind of
# key loses its certificate too, and Xcode makes it another on the next build.
#
#   ASC_KEY_PATH=key.p8 ASC_KEY_ID=... ASC_ISSUER_ID=... ruby scripts/asc-revoke-ci-certs.rb
#
# DRY_RUN=1 lists what it would revoke and revokes nothing.
require "base64"
require "json"
require "net/http"
require "openssl"

HOST = "api.appstoreconnect.apple.com"
MADE_BY_KEY = "Created via API"

def b64(bytes)
  Base64.urlsafe_encode64(bytes).delete("=")
end

# An ES256 token, as App Store Connect asks: good for five minutes.
def token(key_pem, key_id, issuer_id)
  header = { alg: "ES256", kid: key_id, typ: "JWT" }
  claims = { iss: issuer_id, iat: Time.now.to_i, exp: Time.now.to_i + 300, aud: "appstoreconnect-v1" }
  signed = "#{b64(header.to_json)}.#{b64(claims.to_json)}"
  key = OpenSSL::PKey.read(key_pem)
  der = key.sign(OpenSSL::Digest.new("SHA256"), signed)
  # OpenSSL gives the signature as DER; a token wants r and s, 32 bytes each.
  r, s = OpenSSL::ASN1.decode(der).value.map { |n| n.value.to_s(2).rjust(32, "\0") }
  "#{signed}.#{b64(r + s)}"
end

def call(http, verb, path, bearer)
  request = verb.new(path)
  request["Authorization"] = "Bearer #{bearer}"
  response = http.request(request)
  unless response.is_a?(Net::HTTPSuccess)
    abort "App Store Connect answered #{response.code} to #{verb::METHOD} #{path.split('?').first}: #{response.body}"
  end
  response.body.to_s.empty? ? {} : JSON.parse(response.body)
end

def made_by_key?(attributes)
  [attributes["name"], attributes["displayName"]].compact.any? { |n| n.include?(MADE_BY_KEY) }
end

if $PROGRAM_NAME == __FILE__
  key_path, key_id, issuer_id = %w[ASC_KEY_PATH ASC_KEY_ID ASC_ISSUER_ID].map do |name|
    ENV[name].to_s.empty? ? abort("set #{name}") : ENV[name]
  end
  bearer = token(File.read(key_path), key_id, issuer_id)
  dry_run = !ENV["DRY_RUN"].to_s.empty?

  Net::HTTP.start(HOST, 443, use_ssl: true) do |http|
    certificates = []
    path = "/v1/certificates?filter[certificateType]=DEVELOPMENT,IOS_DEVELOPMENT&limit=200"
    while path
      page = call(http, Net::HTTP::Get, path, bearer)
      certificates.concat(page["data"])
      following = page.dig("links", "next")
      path = following && URI(following).request_uri
    end

    revoked = 0
    certificates.each do |certificate|
      a = certificate["attributes"]
      line = "#{a['certificateType']}  #{a['name']}  serial #{a['serialNumber']}  expires #{a['expirationDate']}"
      if !made_by_key?(a)
        puts "kept     #{line}"
      elsif dry_run
        puts "would revoke  #{line}"
      else
        call(http, Net::HTTP::Delete, "/v1/certificates/#{certificate['id']}", bearer)
        puts "revoked  #{line}"
        revoked += 1
      end
    end
    puts "#{certificates.size} development certificates, #{revoked} revoked."
  end
end
