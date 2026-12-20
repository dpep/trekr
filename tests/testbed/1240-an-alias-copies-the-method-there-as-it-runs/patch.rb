class Widget
  alias plain_save save
  alias_method :method_save, :save

  def save
    plain_save
  end
end

class Gizmo
  alias plain_save save
end
