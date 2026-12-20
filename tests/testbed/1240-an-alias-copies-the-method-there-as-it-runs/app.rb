class User
  def name; end
  alias current_name name
end

class Admin < User
  alias admin_name name

  def name; end
end
