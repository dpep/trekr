class Relay
  def ping
    inbox_path
    login_path
  end
end

class LocalRelay < Relay
  def inbox_path = "/local"
end
