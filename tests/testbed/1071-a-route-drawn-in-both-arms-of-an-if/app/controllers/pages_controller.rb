class PagesController < ActionController::Base
  def live = nil
  def debug = nil
  def index = nil
  def show = nil

  def probe
    status_path
    loud_path
    pages_path
  end
end
