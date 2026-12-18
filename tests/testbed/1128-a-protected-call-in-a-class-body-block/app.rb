require "active_support/all"

class Record
  include ActiveSupport::Callbacks
  define_callbacks :save

  set_callback :save, :before do |record|
    record.stamp
  end

  def save
    run_callbacks(:save) { true }
  end

  protected

  def stamp; end
end

Record.new.save
